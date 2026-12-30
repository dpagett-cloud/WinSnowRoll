using System.Runtime.InteropServices;
using System.Text;

namespace WinSnowRoll.Win32;

[StructLayout(LayoutKind.Sequential)]
public struct RECT
{
    public int Left;
    public int Top;
    public int Right;
    public int Bottom;

    public int Width => Right - Left;
    public int Height => Bottom - Top;
}

[StructLayout(LayoutKind.Sequential)]
public struct POINT
{
    public int X;
    public int Y;
}

public sealed record NativeWindowInfo(IntPtr Handle, RECT Bounds);

/// <summary>Small Win32 layer used by the overlay. All coordinates are screen pixels.</summary>
public static class NativeMethods
{
    private const int GWL_EXSTYLE = -20;
    private const int WS_EX_TRANSPARENT = 0x00000020;
    private const int WS_EX_LAYERED = 0x00080000;
    private const int WS_EX_NOACTIVATE = 0x08000000;
    private const int WS_EX_TOOLWINDOW = 0x00000080;
    private const int DWMWA_EXTENDED_FRAME_BOUNDS = 9;
    private const int DWMWA_CLOAKED = 14;

    private delegate int EnumWindowsProc(IntPtr hwnd, IntPtr lParam);
    private static readonly EnumWindowsProc EnumCallback = EnumWindowsCallback;

    [DllImport("user32.dll")]
    private static extern int GetWindowLong(IntPtr hwnd, int index);

    [DllImport("user32.dll")]
    private static extern int SetWindowLong(IntPtr hwnd, int index, int newLong);

    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool IsWindow(IntPtr hwnd);

    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool IsWindowVisible(IntPtr hwnd);

    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool IsIconic(IntPtr hwnd);

    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool GetWindowRect(IntPtr hwnd, out RECT rect);

    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool EnumWindows(EnumWindowsProc callback, IntPtr lParam);

    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    private static extern IntPtr FindWindow(string? className, string? windowName);

    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    private static extern int GetClassName(IntPtr hwnd, StringBuilder className, int maxCount);

    [DllImport("user32.dll", EntryPoint = "DestroyIcon")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool DestroyIconNative(IntPtr icon);

    [DllImport("gdi32.dll", EntryPoint = "DeleteObject")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool DeleteObjectNative(IntPtr hObject);

    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool GetCursorPos(out POINT point);

    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool ScreenToClient(IntPtr hwnd, ref POINT point);

    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool SetProcessDpiAwarenessContext(IntPtr context);

    [DllImport("dwmapi.dll")]
    private static extern int DwmGetWindowAttribute(IntPtr hwnd, int attribute, out RECT value, uint size);

    [DllImport("dwmapi.dll")]
    private static extern int DwmGetWindowAttribute(IntPtr hwnd, int attribute, out int value, uint size);

    public static void UsePerMonitorV2DpiAwareness() =>
        SetProcessDpiAwarenessContext(new IntPtr(-4)); // PER_MONITOR_AWARE_V2

    /// <summary>
    /// Keeps the layered style, but removes WS_EX_TRANSPARENT only while the
    /// pointer is over an interactive snow object.
    /// </summary>
    public static void SetClickThrough(IntPtr hwnd, bool clickThrough)
    {
        int style = GetWindowLong(hwnd, GWL_EXSTYLE);
        style |= WS_EX_LAYERED | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW;

        if (clickThrough)
            style |= WS_EX_TRANSPARENT;
        else
            style &= ~WS_EX_TRANSPARENT;

        SetWindowLong(hwnd, GWL_EXSTYLE, style);
    }

    public static bool GetCursorClientPoint(IntPtr hwnd, out POINT point)
    {
        if (!GetCursorPos(out point))
        {
            point = default;
            return false;
        }

        if (!ScreenToClient(hwnd, ref point))
        {
            point = default;
            return false;
        }

        return true;
    }

    public static POINT ScreenToClientPoint(IntPtr hwnd, POINT point)
    {
        ScreenToClient(hwnd, ref point);
        return point;
    }

    public static IReadOnlyList<NativeWindowInfo> GetDesktopWindows(params IntPtr[] excludeHandles)
    {
        var state = new EnumState(excludeHandles);
        var handle = GCHandle.Alloc(state);

        try
        {
            EnumWindows(EnumCallback, GCHandle.ToIntPtr(handle));
        }
        finally
        {
            handle.Free();
        }

        return state.Windows;
    }

    public static RECT? GetTaskbarBounds()
    {
        IntPtr taskbar = FindWindow("Shell_TrayWnd", null);
        if (taskbar == IntPtr.Zero)
            return null;

        return GetWindowRect(taskbar, out RECT rect) ? rect : null;
    }

    /// <summary>
    /// The stretches of a window's top edge not hidden behind the windows in front of it
    /// (<paramref name="windows"/> in z-order, front first, as <see cref="GetDesktopWindows"/>
    /// lists them), or null when the whole edge is visible. Empty when a window in front covers
    /// all of it. Without this, snow gathers on edges nobody can see and is drawn over the window
    /// covering them.
    /// </summary>
    public static IReadOnlyList<(double From, double To)>? VisibleTopEdge(IReadOnlyList<NativeWindowInfo> windows, int index)
    {
        RECT edge = windows[index].Bounds;
        var parts = new List<(double From, double To)> { (edge.Left, edge.Right) };
        for (int i = 0; i < index && parts.Count > 0; i++)
        {
            RECT front = windows[i].Bounds;
            // A window in front covers the edge only where it reaches down over it.
            if (front.Top > edge.Top || front.Bottom <= edge.Top)
                continue;

            var remaining = new List<(double From, double To)>();
            foreach (var (from, to) in parts)
            {
                if (front.Right <= from || front.Left >= to)
                    remaining.Add((from, to));
                else
                {
                    if (front.Left > from)
                        remaining.Add((from, front.Left));
                    if (front.Right < to)
                        remaining.Add((front.Right, to));
                }
            }

            parts = remaining;
        }

        if (parts.Count == 1 && parts[0].From == edge.Left && parts[0].To == edge.Right)
            return null;
        return parts;
    }

    public static void DestroyIcon(IntPtr icon)
    {
        if (icon != IntPtr.Zero)
            DestroyIconNative(icon);
    }

    public static void DeleteObject(IntPtr hObject)
    {
        if (hObject != IntPtr.Zero)
            DeleteObjectNative(hObject);
    }

    private static int EnumWindowsCallback(IntPtr hwnd, IntPtr lParam)
    {
        var state = GCHandle.FromIntPtr(lParam).Target as EnumState;
        if (state is null)
            return 1;

        if (state.Excluded.Contains(hwnd) || !IsWindow(hwnd) ||
            !IsWindowVisible(hwnd) || IsIconic(hwnd) || IsCloaked(hwnd))
            return 1;

        string className = GetWindowClass(hwnd);
        if (className is "Progman" or "WorkerW" or "Shell_TrayWnd")
            return 1; // the desktop shell, and the primary taskbar, which is handled as the ground surface

        // Tool windows are tooltips, status bubbles and invisible helper windows. Secondary
        // taskbars (multi-monitor) are tool windows too, but they are real landing surfaces.
        if (className != "Shell_SecondaryTray" &&
            (GetWindowLong(hwnd, GWL_EXSTYLE) & WS_EX_TOOLWINDOW) != 0)
            return 1;

        RECT rect;
        int result = DwmGetWindowAttribute(
            hwnd, DWMWA_EXTENDED_FRAME_BOUNDS, out rect, (uint)Marshal.SizeOf<RECT>());

        if (result != 0 || rect.Width <= 0 || rect.Height <= 0)
        {
            if (!GetWindowRect(hwnd, out rect) || rect.Width <= 0 || rect.Height <= 0)
                return 1;
        }

        // Small enough to be a tooltip or a drag image rather than an application window.
        if (rect.Width < 64 || rect.Height < 48)
            return 1;

        state.Windows.Add(new NativeWindowInfo(hwnd, rect));
        return 1;
    }

    private static string GetWindowClass(IntPtr hwnd)
    {
        var buffer = new StringBuilder(128);
        return buffer.ToString(0, GetClassName(hwnd, buffer, buffer.Capacity));
    }

    private static bool IsCloaked(IntPtr hwnd)
    {
        int cloaked;
        return DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, out cloaked, sizeof(int)) == 0 &&
               cloaked != 0;
    }

    private sealed class EnumState
    {
        public EnumState(IEnumerable<IntPtr> excluded)
        {
            Excluded = new HashSet<IntPtr>(excluded);
        }

        public HashSet<IntPtr> Excluded { get; }
        public List<NativeWindowInfo> Windows { get; } = new();
    }
}
