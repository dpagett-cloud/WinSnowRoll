using System.ComponentModel;
using System.Windows;
using System.Windows.Threading;
using WinSnowRoll.Win32;

namespace WinSnowRoll;

/// <summary>
/// Entry point and tray lifetime. There is no App.xaml: the UI is created in code so the
/// project can be compiled with nothing but a C# compiler (see build.cmd).
/// </summary>
public class App : Application
{
    private static Mutex? _instanceMutex;
    private readonly DispatcherTimer _saveTimer;
    private SnowSettings _settings = new();
    private OverlayWindow? _overlay;
    private TrayManager? _tray;

    [STAThread]
    public static void Main()
    {
        // Two overlays would stack snow on snow; the second instance just reports it and exits.
        _instanceMutex = new Mutex(true, @"Local\WinSnowRoll_Overlay", out bool createdNew);
        if (!createdNew)
        {
            MessageBox.Show(
                "WinSnowRoll is already running.",
                "WinSnowRoll",
                MessageBoxButton.OK,
                MessageBoxImage.Information);
            return;
        }

        var app = new App();
        app.Run();
    }

    public App()
    {
        NativeMethods.UsePerMonitorV2DpiAwareness();

        _saveTimer = new DispatcherTimer { Interval = TimeSpan.FromSeconds(1) };
        _saveTimer.Tick += (_, __) =>
        {
            _saveTimer.Stop();
            _settings.Save();
        };
    }

    protected override void OnStartup(StartupEventArgs e)
    {
        base.OnStartup(e);

        try
        {
            _settings = SnowSettings.Load() ?? new SnowSettings();
            _settings.PropertyChanged += OnSettingsChanged;

            _overlay = new OverlayWindow(_settings);
            _overlay.Show();

            _tray = new TrayManager(
                Dispatcher.CurrentDispatcher,
                _overlay.OpenSettings,
                _overlay.ClearSnow,
                _overlay.ToggleSnow,
                _overlay.Exit);
        }
        catch (Exception ex)
        {
            MessageBox.Show(
                ex.Message,
                "WinSnowRoll failed to start",
                MessageBoxButton.OK,
                MessageBoxImage.Error);
            Shutdown(1);
        }
    }

    // Sliders report many changes per second while being dragged; persist them once they settle.
    private void OnSettingsChanged(object? sender, PropertyChangedEventArgs e)
    {
        _saveTimer.Stop();
        _saveTimer.Start();
    }

    protected override void OnExit(ExitEventArgs e)
    {
        _saveTimer.Stop();
        _settings.Save();
        _tray?.Dispose();
        base.OnExit(e);
    }
}
