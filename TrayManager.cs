using System.Drawing;
using System.Windows.Forms;
using System.Windows.Threading;

namespace WinSnowRoll;

/// <summary>Windows 11 notification-area icon and its context menu.</summary>
public sealed class TrayManager : IDisposable
{
    private readonly Dispatcher _dispatcher;
    private readonly NotifyIcon _icon;
    private readonly ContextMenuStrip _menu;

    public TrayManager(
        Dispatcher dispatcher,
        Action openSettings,
        Action clearSnow,
        Action toggleSnow,
        Action exit)
    {
        _dispatcher = dispatcher;
        _menu = new ContextMenuStrip();
        _menu.Items.Add(new ToolStripMenuItem(
            "Settings", null, (_, __) => RunOnUi(openSettings)));
        _menu.Items.Add(new ToolStripMenuItem(
            "Clear Snow", null, (_, __) => RunOnUi(clearSnow)));
        _menu.Items.Add(new ToolStripMenuItem(
            "Toggle Snow", null, (_, __) => RunOnUi(toggleSnow)));
        _menu.Items.Add(new ToolStripMenuItem(
            "Exit", null, (_, __) => RunOnUi(exit)));

        _icon = new NotifyIcon
        {
            Text = "WinSnowRoll",
            Icon = AppIcon.Create(SystemInformation.SmallIconSize.Width),
            Visible = true,
            ContextMenuStrip = _menu
        };
        _icon.DoubleClick += (_, __) => RunOnUi(openSettings);
    }

    private void RunOnUi(Action action) => _dispatcher.Invoke((Delegate)action);

    public void Dispose()
    {
        _icon.Visible = false;
        _icon.Dispose();
        _menu.Dispose();
    }
}
