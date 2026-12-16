using System.Collections.Concurrent;
using NAudio.CoreAudioApi;
using NAudio.Wave;
using NAudio.Wave.SampleProviders;
using TwinAudio.Models;

namespace TwinAudio.Services;

public sealed class AudioMirrorService : IDisposable
{
    private readonly object _sync = new();
    private WasapiLoopbackCapture? _capture;
    private readonly ConcurrentDictionary<string, MirrorOutputSlot> _slots = new();
    private int _latencyMs = 25;
    private volatile bool _isRunning;
    private volatile bool _stoppingIntentionally;
    private volatile float _inputPeak;

    public bool IsRunning => _isRunning;
    public float InputPeak => _inputPeak;
    public int ActiveOutputCount => _slots.Count;
    public string? ActivePrimaryId { get; private set; }
    public IReadOnlyList<(string DeviceId, string Reason)> LastFailedOutputs { get; private set; } = [];

    public event Action<bool, string?>? StateChanged;

    public int LatencyMs
    {
        get => _latencyMs;
        set => _latencyMs = Math.Clamp(value, 10, 300);
    }

    public float GetTargetPeak(string deviceId)
    {
        return _slots.TryGetValue(deviceId, out var slot) ? slot.Peak : 0f;
    }

    public void UpdateTargetVolume(string deviceId, float master, float left, float right, bool isMuted)
    {
        if (_slots.TryGetValue(deviceId, out var slot))
        {
            slot.VolumeProvider.MasterVolume = Math.Clamp(master, 0f, 1.5f);
            slot.VolumeProvider.LeftVolume = Math.Clamp(left, 0f, 1f);
            slot.VolumeProvider.RightVolume = Math.Clamp(right, 0f, 1f);
            slot.VolumeProvider.IsMuted = isMuted;
        }
    }

    public void Start(string primaryDeviceId, IReadOnlyList<MirrorTargetConfig> targets)
    {
        if (string.IsNullOrWhiteSpace(primaryDeviceId))
            throw new ArgumentException("Primary audio device must be selected.");

        var distinctTargets = targets
            .Where(t => !string.IsNullOrWhiteSpace(t.DeviceId) && t.DeviceId != primaryDeviceId)
            .GroupBy(t => t.DeviceId)
            .Select(g => g.First())
            .ToList();

        if (distinctTargets.Count == 0)
            throw new InvalidOperationException("At least one mirrored output device (different from primary) must be selected.");

        lock (_sync)
        {
            StopInternal(notify: false);
            _stoppingIntentionally = false;

            using var enumerator = new MMDeviceEnumerator();
            var primaryDevice = enumerator.GetDevice(primaryDeviceId);

            if (primaryDevice.State != DeviceState.Active)
                throw new InvalidOperationException("Primary audio device is not active.");

            _capture = new WasapiLoopbackCapture(primaryDevice);
            var captureFormat = _capture.WaveFormat;

            var failedDevices = new List<(string DeviceId, string Reason)>();

            foreach (var target in distinctTargets)
            {
                try
                {
                    var targetDevice = enumerator.GetDevice(target.DeviceId);
                    if (targetDevice.State != DeviceState.Active)
                    {
                        failedDevices.Add((target.DeviceId, "Device is not active"));
                        continue;
                    }

                    var slot = CreateOutputSlot(targetDevice, target, captureFormat, _latencyMs);
                    slot.Output.PlaybackStopped += (_, args) =>
                    {
                        if (!_stoppingIntentionally && args.Exception is not null)
                        {
                            RemoveFailedSlot(target.DeviceId, args.Exception.Message);
                        }
                    };

                    slot.Output.Play();
                    _slots[target.DeviceId] = slot;
                }
                catch (Exception ex)
                {
                    failedDevices.Add((target.DeviceId, ex.Message));
                }
            }

            LastFailedOutputs = failedDevices;

            if (_slots.IsEmpty)
            {
                var summary = string.Join("; ", failedDevices.Select(f => f.Reason).Distinct());
                StopInternal(notify: false);
                throw new InvalidOperationException(
                    string.IsNullOrEmpty(summary)
                        ? "None of the selected output devices could be initialized."
                        : $"Could not initialize output devices: {summary}");
            }

            _capture.DataAvailable += (_, args) =>
            {
                if (args.BytesRecorded <= 0)
                    return;

                _inputPeak = ComputeIeeeFloatPeak(args.Buffer, args.BytesRecorded);

                foreach (var slot in _slots.Values)
                {
                    try
                    {
                        if (slot.Buffer.BufferedDuration.TotalMilliseconds > slot.MaxDriftMs)
                        {
                            slot.Buffer.ClearBuffer();
                        }
                        slot.Buffer.AddSamples(args.Buffer, 0, args.BytesRecorded);
                    }
                    catch
                    {
                        // Keep remaining outputs playing even if one buffer errors
                    }
                }
            };

            _capture.RecordingStopped += (_, args) =>
            {
                if (!_stoppingIntentionally && args.Exception is not null)
                {
                    HandleUnexpectedStop($"Capture stopped: {args.Exception.Message}");
                }
            };

            _capture.StartRecording();
            ActivePrimaryId = primaryDeviceId;
            _isRunning = true;
        }

        StateChanged?.Invoke(true, null);
    }

    private static MirrorOutputSlot CreateOutputSlot(
        MMDevice targetDevice,
        MirrorTargetConfig config,
        WaveFormat captureFormat,
        int latencyMs)
    {
        bool isBluetooth = DeviceWatcherService.DetectTransport(targetDevice) == AudioTransportType.Bluetooth;
        int effectiveLatency = isBluetooth ? Math.Max(latencyMs, 60) : latencyMs;

        var buffer = new BufferedWaveProvider(captureFormat)
        {
            DiscardOnBufferOverflow = true,
            ReadFully = true,
            BufferDuration = TimeSpan.FromSeconds(2)
        };

        var targetFormat = targetDevice.AudioClient.MixFormat;
        ISampleProvider pipeline = buffer.ToSampleProvider();
        pipeline = MatchChannels(pipeline, targetFormat.Channels);

        if (pipeline.WaveFormat.SampleRate != targetFormat.SampleRate)
        {
            pipeline = new WdlResamplingSampleProvider(pipeline, targetFormat.SampleRate);
        }

        var volumeProvider = new StereoChannelVolumeSampleProvider(pipeline)
        {
            MasterVolume = Math.Clamp(config.Volume, 0f, 1.5f),
            LeftVolume = Math.Clamp(config.LeftVolume, 0f, 1f),
            RightVolume = Math.Clamp(config.RightVolume, 0f, 1f),
            IsMuted = config.IsMuted
        };

        var slot = new MirrorOutputSlot
        {
            DeviceId = targetDevice.ID,
            Buffer = buffer,
            VolumeProvider = volumeProvider,
            MaxDriftMs = Math.Max(effectiveLatency * 6.0, isBluetooth ? 300.0 : 180.0),
            Output = null!
        };

        var meterProvider = new PeakMeterSampleProvider(volumeProvider, peak => slot.Peak = peak);
        slot.Output = InitializeOutputWithFallback(targetDevice, meterProvider, effectiveLatency, isBluetooth);

        return slot;
    }

    private static WasapiOut InitializeOutputWithFallback(
        MMDevice targetDevice,
        ISampleProvider provider,
        int latencyMs,
        bool isBluetooth)
    {
        bool preferEventSync = !isBluetooth;
        var primaryAttempt = new WasapiOut(targetDevice, AudioClientShareMode.Shared, preferEventSync, latencyMs);
        try
        {
            primaryAttempt.Init(provider);
            return primaryAttempt;
        }
        catch
        {
            primaryAttempt.Dispose();
            var fallback = new WasapiOut(targetDevice, AudioClientShareMode.Shared, !preferEventSync, Math.Max(latencyMs, 60));
            fallback.Init(provider);
            return fallback;
        }
    }

    private void RemoveFailedSlot(string deviceId, string reason)
    {
        if (_slots.TryRemove(deviceId, out var slot))
        {
            slot.Dispose();
        }

        if (_slots.IsEmpty && _isRunning && !_stoppingIntentionally)
        {
            HandleUnexpectedStop($"Output stopped: {reason}");
        }
    }

    public void Stop()
    {
        lock (_sync)
        {
            StopInternal(notify: true);
        }
    }

    private void HandleUnexpectedStop(string reason)
    {
        Task.Run(() =>
        {
            lock (_sync)
            {
                if (!_isRunning || _stoppingIntentionally) return;
                StopInternal(notify: false);
            }
            StateChanged?.Invoke(false, reason);
        });
    }

    private void StopInternal(bool notify)
    {
        _stoppingIntentionally = true;
        _isRunning = false;
        _inputPeak = 0f;

        if (_capture is not null)
        {
            try { _capture.StopRecording(); } catch { }
            try { _capture.Dispose(); } catch { }
            _capture = null;
        }

        foreach (var kvp in _slots)
        {
            kvp.Value.Dispose();
        }
        _slots.Clear();

        if (notify)
        {
            StateChanged?.Invoke(false, null);
        }
    }

    private static ISampleProvider MatchChannels(ISampleProvider source, int targetChannels)
    {
        int sourceChannels = source.WaveFormat.Channels;
        if (sourceChannels == targetChannels)
            return source;

        if (sourceChannels == 1 && targetChannels == 2)
            return new MonoToStereoSampleProvider(source);

        if (sourceChannels == 2 && targetChannels == 1)
            return new StereoToMonoSampleProvider(source);

        var mux = new MultiplexingSampleProvider([source], targetChannels);
        for (int ch = 0; ch < targetChannels; ch++)
        {
            mux.ConnectInputToOutput(ch % sourceChannels, ch);
        }
        return mux;
    }

    private static float ComputeIeeeFloatPeak(byte[] buffer, int bytesRecorded)
    {
        float max = 0f;
        for (int i = 0; i + 3 < bytesRecorded; i += 4)
        {
            float sample = MathF.Abs(BitConverter.ToSingle(buffer, i));
            if (sample > max) max = sample;
        }
        return Math.Min(max, 1f);
    }

    public void Dispose()
    {
        Stop();
    }

    private sealed class MirrorOutputSlot : IDisposable
    {
        public required string DeviceId { get; init; }
        public required WasapiOut Output { get; set; }
        public required BufferedWaveProvider Buffer { get; init; }
        public required StereoChannelVolumeSampleProvider VolumeProvider { get; init; }
        public required double MaxDriftMs { get; init; }
        public volatile float Peak;

        public void Dispose()
        {
            try { Output.Stop(); } catch { }
            try { Output.Dispose(); } catch { }
            Buffer.ClearBuffer();
        }
    }

    private sealed class StereoChannelVolumeSampleProvider(ISampleProvider source) : ISampleProvider
    {
        public WaveFormat WaveFormat => source.WaveFormat;
        public float MasterVolume { get; set; } = 1.0f;
        public float LeftVolume { get; set; } = 1.0f;
        public float RightVolume { get; set; } = 1.0f;
        public bool IsMuted { get; set; }

        public int Read(float[] buffer, int offset, int count)
        {
            int read = source.Read(buffer, offset, count);
            if (IsMuted)
            {
                Array.Clear(buffer, offset, read);
                return read;
            }

            int channels = WaveFormat.Channels;
            float leftGain = MasterVolume * LeftVolume;
            float rightGain = MasterVolume * RightVolume;

            if (channels == 1)
            {
                float monoGain = MasterVolume * ((LeftVolume + RightVolume) * 0.5f);
                for (int i = 0; i < read; i++)
                {
                    buffer[offset + i] *= monoGain;
                }
            }
            else
            {
                for (int i = 0; i < read; i++)
                {
                    int ch = i % channels;
                    float gain = ch == 0 ? leftGain : (ch == 1 ? rightGain : MasterVolume);
                    buffer[offset + i] *= gain;
                }
            }

            return read;
        }
    }

    private sealed class PeakMeterSampleProvider(ISampleProvider source, Action<float> onPeak) : ISampleProvider
    {
        public WaveFormat WaveFormat => source.WaveFormat;

        public int Read(float[] buffer, int offset, int count)
        {
            int read = source.Read(buffer, offset, count);
            float max = 0f;
            for (int i = 0; i < read; i++)
            {
                float abs = MathF.Abs(buffer[offset + i]);
                if (abs > max) max = abs;
            }
            onPeak(Math.Min(max, 1f));
            return read;
        }
    }
}
