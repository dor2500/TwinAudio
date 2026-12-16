using System.Windows;
using System.Windows.Media;
using MediaBrush = System.Windows.Media.SolidColorBrush;
using MediaColor = System.Windows.Media.Color;

namespace TwinAudio;

public partial class App : System.Windows.Application
{
    private Mutex? _singleInstanceMutex;

    protected override void OnStartup(StartupEventArgs e)
    {
        _singleInstanceMutex = new Mutex(true, "TwinAudio_SingleInstance_Mutex", out bool createdNew);
        if (!createdNew)
        {
            System.Windows.MessageBox.Show(
                "TwinAudio is already running. Check the system tray.",
                "TwinAudio",
                MessageBoxButton.OK,
                MessageBoxImage.Information);
            Shutdown();
            return;
        }

        base.OnStartup(e);
    }

    public static void ApplyTheme(bool isLight)
    {
        var res = Current.Resources;
        if (isLight)
        {
            SetBrush(res, "WindowBgBrush", "#F1F5F9");
            SetBrush(res, "CardBgBrush", "#FFFFFF");
            SetBrush(res, "CardBorderBrush", "#CBD5E1");
            SetBrush(res, "TextPrimaryBrush", "#0F172A");
            SetBrush(res, "TextSecondaryBrush", "#475569");
            SetBrush(res, "TextCheckBoxBrush", "#334155");
            SetBrush(res, "ControlBgBrush", "#F8FAFC");
            SetBrush(res, "SubtleBtnBgBrush", "#E2E8F0");
            SetBrush(res, "SubtleBtnHoverBrush", "#CBD5E1");
            SetBrush(res, "SubtleBtnPressedBrush", "#94A3B8");
            SetBrush(res, "ComboHoverBrush", "#E2E8F0");
            SetBrush(res, "ComboSelectedBrush", "#BAE6FD");
            SetBrush(res, "MeterTrackBrush", "#E2E8F0");
            SetBrush(res, "AddOutputBgBrush", "#EDE9FE");
            SetBrush(res, "AddOutputBorderBrush", "#8B5CF6");
            SetBrush(res, "PrimaryAccentBrush", "#0284C7");
            SetBrush(res, "SecondaryAccentBrush", "#7C3AED");
            SetBrush(res, "MuteActiveBgBrush", "#FEE2E2");
            SetBrush(res, "MuteActiveFgBrush", "#991B1B");
        }
        else
        {
            SetBrush(res, "WindowBgBrush", "#0F172A");
            SetBrush(res, "CardBgBrush", "#1E293B");
            SetBrush(res, "CardBorderBrush", "#334155");
            SetBrush(res, "TextPrimaryBrush", "#F8FAFC");
            SetBrush(res, "TextSecondaryBrush", "#94A3B8");
            SetBrush(res, "TextCheckBoxBrush", "#CBD5E1");
            SetBrush(res, "ControlBgBrush", "#0F172A");
            SetBrush(res, "SubtleBtnBgBrush", "#1E293B");
            SetBrush(res, "SubtleBtnHoverBrush", "#273549");
            SetBrush(res, "SubtleBtnPressedBrush", "#334155");
            SetBrush(res, "ComboHoverBrush", "#1E293B");
            SetBrush(res, "ComboSelectedBrush", "#0369A1");
            SetBrush(res, "MeterTrackBrush", "#0F172A");
            SetBrush(res, "AddOutputBgBrush", "#1E1B4B");
            SetBrush(res, "AddOutputBorderBrush", "#6D28D9");
            SetBrush(res, "PrimaryAccentBrush", "#38BDF8");
            SetBrush(res, "SecondaryAccentBrush", "#A78BFA");
            SetBrush(res, "MuteActiveBgBrush", "#7F1D1D");
            SetBrush(res, "MuteActiveFgBrush", "#FFFFFF");
        }
    }

    private static void SetBrush(ResourceDictionary res, string key, string hex)
    {
        var color = (MediaColor)System.Windows.Media.ColorConverter.ConvertFromString(hex);
        res[key] = new MediaBrush(color);
    }

    protected override void OnExit(ExitEventArgs e)
    {
        _singleInstanceMutex?.ReleaseMutex();
        _singleInstanceMutex?.Dispose();
        base.OnExit(e);
    }
}
