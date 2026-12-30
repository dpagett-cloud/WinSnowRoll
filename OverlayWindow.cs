using System.Diagnostics;
using System.Windows;
using System.Windows.Input;
using System.Windows.Interop;
using System.Windows.Media;
using System.Windows.Threading;
using WinSnowRoll.Win32;

namespace WinSnowRoll;

/// <summary>
/// Transparent virtual-screen overlay and Win32 hook. The window is created in code
/// (no XAML) so the project compiles with a plain C# compiler — see build.cmd.
/// </summary>
public class OverlayWindow : Window
{
    private const int WM_NCHITTEST = 0x0084;
    private static readonly IntPtr HTTRANSPARENT = new(-1);

    private const double TargetFrameSeconds = 0.015; // about 60 Hz
    private static readonly TimeSpan IdleFrameInterval = TimeSpan.FromMilliseconds(100);
    private static readonly TimeSpan ActiveSurfaceInterval = TimeSpan.FromMilliseconds(300);
    private static readonly TimeSpan IdleSurfaceInterval = TimeSpan.FromSeconds(2);

    private readonly SnowSettings _settings;
    private readonly SnowEngine _engine;
    private readonly DispatcherTimer _surfaceTimer;
    private readonly DispatcherTimer _idleTimer;
    private readonly SnowCanvas SnowSurface;
    private SettingsWindow? _settingsWindow;
    private IntPtr _hwnd;
    private HwndSource? _hwndSource;
    private bool _clickThrough = true;
    private bool _renderingAttached;
    private bool _renderedVisible = true;
    private double _frameAccumulator;
    private long _lastFrameTimestamp = Stopwatch.GetTimestamp();

    public OverlayWindow(SnowSettings settings)
    {
        Title = "WinSnowRoll";
        WindowStartupLocation = WindowStartupLocation.Manual;
        WindowStyle = WindowStyle.None;
        AllowsTransparency = true;
        // Alpha 1 rather than 0: a layered window only receives mouse input where it is not fully
        // transparent, so this keeps the hover halo around snow clickable while staying invisible.
        Background = new SolidColorBrush(Color.FromArgb(1, 0, 0, 0));
        Topmost = true;
        ShowInTaskbar = false;
        ShowActivated = false; // never take focus from the window the user is working in
        ResizeMode = ResizeMode.NoResize;

        _settings = settings;
        _engine = new SnowEngine(settings);
        SnowSurface = new SnowCanvas { Engine = _engine };
        Content = SnowSurface;

        Left = SystemParameters.VirtualScreenLeft;
        Top = SystemParameters.VirtualScreenTop;
        Width = SystemParameters.VirtualScreenWidth;
        Height = SystemParameters.VirtualScreenHeight;

        _surfaceTimer = new DispatcherTimer
        {
            Interval = ActiveSurfaceInterval
        };
        _surfaceTimer.Tick += (_, __) => RefreshSurfaces();

        _idleTimer = new DispatcherTimer
        {
            Interval = IdleFrameInterval
        };
        _idleTimer.Tick += (_, __) => IdleTick();

        Loaded += OnLoaded;
        Closed += OnClosed;
        SizeChanged += (_, __) => _engine.SetScreenSize(ActualWidth, ActualHeight);
        // Capture can be taken away mid-drag (Alt+Tab, a UAC prompt): drop the ball instead of
        // leaving it glued to the pointer.
        SnowSurface.LostMouseCapture += (_, __) => _engine.CaptureLost();
    }

    public void OpenSettings()
    {
        if (_settingsWindow is { IsVisible: true })
        {
            _settingsWindow.Activate();
            return;
        }

        var window = new SettingsWindow(_settings, _engine);
        _settingsWindow = window;
        window.Closed += (_, __) =>
        {
            if (ReferenceEquals(_settingsWindow, window))
                _settingsWindow = null;
        };
        window.Show();
    }

    public void ClearSnow()
    {
        SnowSurface.ReleaseMouseCapture();
        _engine.ClearSnow();
    }

    public void ToggleSnow()
    {
        SnowSurface.ReleaseMouseCapture();
        _engine.Toggle();
    }

    public void Exit() => Application.Current.Shutdown();

    protected override void OnSourceInitialized(EventArgs e)
    {
        base.OnSourceInitialized(e);
        _hwnd = new WindowInteropHelper(this).Handle;
        _hwndSource = PresentationSource.FromVisual(this) as HwndSource;
        _hwndSource?.AddHook(WindowProc);
        NativeMethods.SetClickThrough(_hwnd, true);
    }

    private void OnLoaded(object? sender, RoutedEventArgs e)
    {
        // WPF rewrites the extended window style while it is creating the source; apply ours last.
        NativeMethods.SetClickThrough(_hwnd, _clickThrough);

        _engine.SetScreenSize(ActualWidth, ActualHeight);
        RefreshSurfaces();
        _idleTimer.Start();
        _surfaceTimer.Start();
    }

    private void OnClosed(object? sender, EventArgs e)
    {
        DetachRendering();
        _idleTimer.Stop();
        _surfaceTimer.Stop();
        _hwndSource?.RemoveHook(WindowProc);
    }

    private IntPtr WindowProc(
        IntPtr hwnd,
        int message,
        IntPtr wParam,
        IntPtr lParam,
        ref bool handled)
    {
        if (message == WM_NCHITTEST && _clickThrough)
        {
            handled = true;
            return HTTRANSPARENT;
        }

        handled = false;
        return IntPtr.Zero;
    }

    // CompositionTarget.Rendering is a plain EventHandler that fires at the display's refresh rate,
    // which is what the simulation should run at while snow is on screen. Merely being subscribed
    // makes WPF recompose the whole layered window every frame, though — some 40% of a core on a
    // 1080p screen even with nothing to draw — so as soon as the screen is empty the loop drops
    // back to this slow timer until something is visible again.
    private void IdleTick()
    {
        if (_renderingAttached)
            return;

        if (FrameStep())
        {
            CompositionTarget.Rendering += OnRendering;
            _renderingAttached = true;
        }
    }

    private void OnRendering(object? sender, EventArgs e)
    {
        if (!FrameStep())
            DetachRendering();
    }

    private void DetachRendering()
    {
        if (!_renderingAttached)
            return;

        CompositionTarget.Rendering -= OnRendering;
        _renderingAttached = false;
    }

    /// <summary>Advances the simulation by the time since the last step; true if anything is on screen.</summary>
    private bool FrameStep()
    {
        long now = Stopwatch.GetTimestamp();
        double delta = (now - _lastFrameTimestamp) / (double)Stopwatch.Frequency;
        _lastFrameTimestamp = now;

        // Hold the simulation to about 60 Hz should the display run faster.
        _frameAccumulator += Math.Min(delta, 0.1);
        if (_frameAccumulator < TargetFrameSeconds)
            return _engine.HasVisibleSnow;
        double elapsed = _frameAccumulator;
        _frameAccumulator = Math.Min(_frameAccumulator - TargetFrameSeconds, TargetFrameSeconds);

        _engine.Update(elapsed);
        UpdatePointer();

        // Redrawing the full-screen layered window is the expensive part: only invalidate while
        // something is on screen. One extra frame clears the last sprites.
        bool visible = _engine.HasVisibleSnow;
        if (visible || _renderedVisible)
            SnowSurface.InvalidateVisual();
        _renderedVisible = visible;

        // Nothing can land while the screen is empty, and enumerating windows costs a DWM round
        // trip per window: refresh the surfaces rarely then.
        TimeSpan surfaceInterval = visible ? ActiveSurfaceInterval : IdleSurfaceInterval;
        if (_surfaceTimer.Interval != surfaceInterval)
            _surfaceTimer.Interval = surfaceInterval;

        return visible;
    }

    private void UpdatePointer()
    {
        if (_hwnd == IntPtr.Zero ||
            !NativeMethods.GetCursorClientPoint(_hwnd, out var nativePoint))
            return;

        var dpi = VisualTreeHelper.GetDpi(this);
        var cursor = new Point(
            nativePoint.X / dpi.DpiScaleX,
            nativePoint.Y / dpi.DpiScaleY);

        _engine.UpdateHover(cursor);

        bool clickThrough = !_engine.WantsMouse;
        if (clickThrough != _clickThrough)
        {
            NativeMethods.SetClickThrough(_hwnd, clickThrough);
            _clickThrough = clickThrough;
        }

        Cursor = _engine.CursorKind switch
        {
            SnowCursorKind.Snowball => Cursors.Hand,
            SnowCursorKind.Snow => Cursors.SizeAll,
            _ => Cursors.Arrow
        };
    }

    protected override void OnMouseDown(MouseButtonEventArgs e)
    {
        base.OnMouseDown(e);
        if (e.ChangedButton != MouseButton.Left)
            return;

        if (_engine.MouseDown(e.GetPosition(this)))
        {
            SnowSurface.CaptureMouse();
            e.Handled = true;
        }
    }

    protected override void OnMouseMove(MouseEventArgs e)
    {
        base.OnMouseMove(e);
        _engine.MouseMove(e.GetPosition(this));
        if (_engine.IsDragging)
            e.Handled = true;
    }

    protected override void OnMouseUp(MouseButtonEventArgs e)
    {
        base.OnMouseUp(e);
        if (e.ChangedButton == MouseButton.Left &&
            _engine.MouseUp(e.GetPosition(this)))
        {
            SnowSurface.ReleaseMouseCapture();
            e.Handled = true;
        }
    }

    private void RefreshSurfaces()
    {
        if (_hwnd == IntPtr.Zero)
            return;

        var dpi = VisualTreeHelper.GetDpi(this);
        // EnumWindows lists the windows in front first.
        var nativeWindows = NativeMethods.GetDesktopWindows(_hwnd, GetSettingsHwnd());
        var surfaces = new List<DesktopSurface>(nativeWindows.Count);

        for (int i = 0; i < nativeWindows.Count; i++)
        {
            var window = nativeWindows[i];
            // Only the visible part of an edge catches snow; see NativeMethods.VisibleTopEdge.
            surfaces.Add(ToSurface(window.Handle, window.Bounds, dpi, NativeMethods.VisibleTopEdge(nativeWindows, i)));
        }

        RECT? taskbar = NativeMethods.GetTaskbarBounds();
        DesktopSurface ground = taskbar is RECT rect
            ? ToSurface(SnowEngine.GroundId, rect, dpi, null)
            : new DesktopSurface(
                SnowEngine.GroundId,
                0,
                ActualHeight - 40,
                ActualWidth,
                ActualHeight);

        _engine.SetScreenSize(ActualWidth, ActualHeight);
        _engine.SetSurfaces(surfaces, ground);
    }

    private IntPtr GetSettingsHwnd() =>
        _settingsWindow is null
            ? IntPtr.Zero
            : new WindowInteropHelper(_settingsWindow).Handle;

    private DesktopSurface ToSurface(IntPtr id, RECT rect, DpiScale dpi, IReadOnlyList<(double From, double To)>? spans)
    {
        var topLeft = NativeMethods.ScreenToClientPoint(
            _hwnd, new POINT { X = rect.Left, Y = rect.Top });
        var bottomRight = NativeMethods.ScreenToClientPoint(
            _hwnd, new POINT { X = rect.Right, Y = rect.Bottom });

        var visible = spans?.Select(span => (
                From: NativeMethods.ScreenToClientPoint(_hwnd, new POINT { X = (int)span.From, Y = 0 }).X / dpi.DpiScaleX,
                To: NativeMethods.ScreenToClientPoint(_hwnd, new POINT { X = (int)span.To, Y = 0 }).X / dpi.DpiScaleX))
            .ToList();

        return new DesktopSurface(
            id,
            topLeft.X / dpi.DpiScaleX,
            topLeft.Y / dpi.DpiScaleY,
            bottomRight.X / dpi.DpiScaleX,
            bottomRight.Y / dpi.DpiScaleY,
            visible);
    }
}
