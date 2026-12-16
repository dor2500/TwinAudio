using NAudio.CoreAudioApi;
using NAudio.Wave;
using NAudio.Wave.SampleProviders;
using TwinAudio.Models;

namespace TwinAudio.Services;

public sealed class AudioMirrorService : IDisposable
{
    private readonly object _sync = new();
    private WasapiLoopbackCapture? _capture;
    private WasapiOut? _output;
    private BufferedWaveProvider? _buffer;
    private StereoChannelVolumeSampleProvider? _volumeProvider;
    private float _volume = 1.0f;
    private float _leftVolume = 1.0f;
    private float _rightVolume = 1.0f;
    private bool _muted;
    private int _latencyMs = 25;
    private volatile bool _isRunning;
    private volatile bool _stoppingIntentionally;
    private volatile float _inputPeak;
    private volatile float _outputPeak;

    public bool IsRunning => _isRunning;
    public float InputPeak => _inputPeak;
    public float OutputPeak => _outputPeak;
    public string? ActivePrimaryId { get; private set; }
    public string? ActiveSecondaryId { get; private set; }

    public event Action<bool, string?>? StateChanged;

    public float Volume
    {
        get => _volume;
        set
        {
            _volume = Math.Clamp(value, 0f, 1.5f);
            UpdateVolumeProvider();
        }
    }

    public float LeftVolume
    {
        get => _leftVolume;
        set
        {
            _leftVolume = Math.Clamp(value, 0f, 1f);
            UpdateVolumeProvider();
        }
    }

    public float RightVolume
    {
        get => _rightVolume;
        set
        {
            _rightVolume = Math.Clamp(value, 0f, 1f);
            UpdateVolumeProvider();
        }
    }

    public bool IsMuted
    {
        get => _muted;
        set
        {
            _muted = value;
            UpdateVolumeProvider();
        }
    }

    public int LatencyMs
    {
        get => _latencyMs;
        set => _latencyMs = Math.Clamp(value, 10, 300);
    }

    public void Start(string primaryDeviceId, string secondaryDeviceId)
    {
        if (string.IsNullOrWhiteSpace(primaryDeviceId) || string.IsNullOrWhiteSpace(secondaryDeviceId))
            throw new ArgumentException("Both primary and secondary audio devices must be selected.");

        if (primaryDeviceId == secondaryDeviceId)
            throw new InvalidOperationException("Primary and secondary devices must be different.");

        lock (_sync)
        {
            StopInternal(notify: false);
            _stoppingIntentionally = false;

            using var enumerator = new MMDeviceEnumerator();
            var primaryDevice = enumerator.GetDevice(primaryDeviceId);
            var secondaryDevice = enumerator.GetDevice(secondaryDeviceId);

            if (primaryDevice.State != DeviceState.Active)
                throw new InvalidOperationException("Primary headphones are not active.");

            if (secondaryDevice.State != DeviceState.Active)
                throw new InvalidOperationException("Secondary headphones are not active.");

            _capture = new WasapiLoopbackCapture(primaryDevice);
            var captureFormat = _capture.WaveFormat;

            bool isSecondaryBluetooth =
                DeviceWatcherService.DetectTransport(secondaryDevice) == AudioTransportType.Bluetooth;

            int effectiveLatency = isSecondaryBluetooth
                ? Math.Max(_latencyMs, 60)
                : _latencyMs;

            _buffer = new BufferedWaveProvider(captureFormat)
            {
                DiscardOnBufferOverflow = true,
                ReadFully = true,
                BufferDuration = TimeSpan.FromMilliseconds(Math.Max(800, effectiveLatency * 5))
            };

            var targetFormat = secondaryDevice.AudioClient.MixFormat;

            ISampleProvider pipeline = _buffer.ToSampleProvider();
            pipeline = MatchChannels(pipeline, targetFormat.Channels);

            if (pipeline.WaveFormat.SampleRate != targetFormat.SampleRate)
            {
                pipeline = new WdlResamplingSampleProvider(pipeline, targetFormat.SampleRate);
            }

            _volumeProvider = new StereoChannelVolumeSampleProvider(pipeline)
            {
                MasterVolume = _volume,
                LeftVolume = _leftVolume,
                RightVolume = _rightVolume,
                IsMuted = _muted
            };

            var meterProvider = new PeakMeterSampleProvider(_volumeProvider, peak => _outputPeak = peak);

            // Some Bluetooth A2DP drivers fail with event-driven WASAPI; fall back to timer-driven mode if needed.
            _output = InitializeOutputWithFallback(secondaryDevice, meterProvider, effectiveLatency, isSecondaryBluetooth);

            var maxDriftMs = Math.Max(effectiveLatency * 3.5, isSecondaryBluetooth ? 180.0 : 90.0);

            _capture.DataAvailable += (_, args) =>
            {
                var buf = _buffer;
                if (buf is null || args.BytesRecorded <= 0)
                    return;

                _inputPeak = ComputeIeeeFloatPeak(args.Buffer, args.BytesRecorded);

                if (buf.BufferedDuration.TotalMilliseconds > maxDriftMs)
                {
                    buf.ClearBuffer();
                }

                buf.AddSamples(args.Buffer, 0, args.BytesRecorded);
            };

            _capture.RecordingStopped += (_, args) =>
            {
                if (!_stoppingIntentionally && args.Exception is not null)
                {
                    HandleUnexpectedStop($"Capture stopped: {args.Exception.Message}");
                }
            };

            _output.PlaybackStopped += (_, args) =>
            {
                if (!_stoppingIntentionally && args.Exception is not null)
                {
                    HandleUnexpectedStop($"Playback stopped: {args.Exception.Message}");
                }
            };

            _output.Play();
            _capture.StartRecording();

            ActivePrimaryId = primaryDeviceId;
            ActiveSecondaryId = secondaryDeviceId;
            _isRunning = true;
        }

        StateChanged?.Invoke(true, null);
    }

    private static WasapiOut InitializeOutputWithFallback(
        MMDevice secondaryDevice,
        ISampleProvider provider,
        int latencyMs,
        bool isBluetooth)
    {
        bool preferEventSync = !isBluetooth;
        var primaryAttempt = new WasapiOut(secondaryDevice, AudioClientShareMode.Shared, preferEventSync, latencyMs);
        try
        {
            primaryAttempt.Init(provider);
            return primaryAttempt;
        }
        catch
        {
            primaryAttempt.Dispose();
            var fallback = new WasapiOut(secondaryDevice, AudioClientShareMode.Shared, !preferEventSync, Math.Max(latencyMs, 60));
            fallback.Init(provider);
            return fallback;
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
        _outputPeak = 0f;

        if (_capture is not null)
        {
            try { _capture.StopRecording(); } catch { }
            try { _capture.Dispose(); } catch { }
            _capture = null;
        }

        if (_output is not null)
        {
            try { _output.Stop(); } catch { }
            try { _output.Dispose(); } catch { }
            _output = null;
        }

        _buffer?.ClearBuffer();
        _buffer = null;
        _volumeProvider = null;

        if (notify)
        {
            StateChanged?.Invoke(false, null);
        }
    }

    private void UpdateVolumeProvider()
    {
        var vp = _volumeProvider;
        if (vp is not null)
        {
            vp.MasterVolume = _volume;
            vp.LeftVolume = _leftVolume;
            vp.RightVolume = _rightVolume;
            vp.IsMuted = _muted;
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
