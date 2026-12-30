using System.Drawing;
using System.Drawing.Drawing2D;
using WinSnowRoll.Win32;

namespace WinSnowRoll;

/// <summary>Draws the snowflake used as the tray and window icon.</summary>
internal static class AppIcon
{
    /// <summary>A GDI icon, for the Windows Forms tray.</summary>
    public static Icon Create(int size)
    {
        using var bitmap = CreateBitmap(size);
        IntPtr handle = bitmap.GetHicon();
        try
        {
            // Clone so the Icon owns its data, then release the native handle.
            return (Icon)Icon.FromHandle(handle).Clone();
        }
        finally
        {
            NativeMethods.DestroyIcon(handle);
        }
    }

    /// <summary>The same drawing as a WPF image, for window title bars.</summary>
    public static System.Windows.Media.ImageSource CreateWpf(int size)
    {
        using var bitmap = CreateBitmap(size);
        IntPtr handle = bitmap.GetHbitmap();
        try
        {
            var source = System.Windows.Interop.Imaging.CreateBitmapSourceFromHBitmap(
                handle, IntPtr.Zero, System.Windows.Int32Rect.Empty,
                System.Windows.Media.Imaging.BitmapSizeOptions.FromEmptyOptions());
            source.Freeze();
            return source;
        }
        finally
        {
            NativeMethods.DeleteObject(handle);
        }
    }

    private static Bitmap CreateBitmap(int size)
    {
        var bitmap = new Bitmap(size, size);
        using var g = Graphics.FromImage(bitmap);
        g.SmoothingMode = SmoothingMode.AntiAlias;
        g.Clear(Color.Transparent);

        float center = size / 2f;
        float arm = size * 0.42f;
        float branch = arm * 0.38f;
        using var armPen = new Pen(Color.White, Math.Max(1f, size * 0.09f))
        {
            StartCap = LineCap.Round,
            EndCap = LineCap.Round
        };
        using var branchPen = new Pen(Color.FromArgb(230, 235, 255), Math.Max(1f, size * 0.06f))
        {
            StartCap = LineCap.Round,
            EndCap = LineCap.Round
        };

        for (int k = 0; k < 6; k++)
        {
            double angle = k * Math.PI / 3 - Math.PI / 2;
            float dx = (float)Math.Cos(angle);
            float dy = (float)Math.Sin(angle);
            g.DrawLine(armPen, center, center, center + dx * arm, center + dy * arm);

            float jointX = center + dx * arm * 0.58f;
            float jointY = center + dy * arm * 0.58f;
            foreach (int side in new[] { -1, 1 })
            {
                double fork = angle + side * Math.PI / 3;
                g.DrawLine(branchPen, jointX, jointY,
                    jointX + (float)Math.Cos(fork) * branch,
                    jointY + (float)Math.Sin(fork) * branch);
            }
        }

        return bitmap;
    }
}
