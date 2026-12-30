using System.Windows;
using System.Windows.Media;
using System.Windows.Media.Imaging;

namespace WinSnowRoll;

/// <summary>WPF retained-mode renderer for the current snow simulation state.</summary>
public sealed class SnowCanvas : FrameworkElement
{
    private static readonly Brush SnowBrush = Brushes.White;
    private static readonly Brush ShadeBrush = Brushes.LightGray;
    private static readonly Brush CoalBrush = Brushes.DarkSlateGray;
    private static readonly Brush CarrotBrush = Brushes.DarkOrange;

    /// <summary>The cool grey a deep layer shades to at its base.</summary>
    private static readonly byte ShadeRed = 205;
    private static readonly byte ShadeGreen = 212;
    private static readonly byte ShadeBlue = 220;

    private SnowEngine? _engine;

    // One pixel buffer per layer, repainted only where the layer changed. A layer is a few
    // thousand pixels at most, so this is far cheaper than composing thousands of shapes.
    private readonly Dictionary<SnowLayer, LayerBitmap> _layerBitmaps = new();

    private sealed class LayerBitmap
    {
        public int Height;
        public WriteableBitmap Bitmap = null!;
        public byte[] Pixels = null!; // Pbgra32, row-major
    }

    public SnowEngine? Engine
    {
        get => _engine;
        set
        {
            _engine = value;
            _layerBitmaps.Clear();
            InvalidateVisual();
        }
    }

    protected override void OnRender(DrawingContext drawingContext)
    {
        base.OnRender(drawingContext);
        if (_engine is null)
            return;

        foreach (var flake in _engine.Flakes)
        {
            double r = Math.Max(0.5, flake.Radius);
            DrawEllipse(drawingContext, SnowBrush, flake.X, flake.Y, r, r);
        }

        foreach (var layer in _engine.Layers)
            DrawLayer(drawingContext, layer);

        // Buffers of layers that are gone (melted, or their window closed) are of no use to any
        // other: a layer that appears later starts fresh.
        if (_layerBitmaps.Count > _engine.Layers.Count)
        {
            var live = new HashSet<SnowLayer>(_engine.Layers);
            foreach (var stale in _layerBitmaps.Keys.Where(key => !live.Contains(key)).ToList())
                _layerBitmaps.Remove(stale);
        }

        foreach (var item in _engine.Objects)
            DrawSnowball(drawingContext, item);
    }

    /// <summary>
    /// Settled snow, drawn column by column into the layer's pixel buffer: from the edge up to
    /// the depth at that column, with an anti-aliased crest, white above and shading towards a
    /// cool grey at the base — which is what gives the layer the look of a blanket with some
    /// thickness rather than of a flat white shape.
    /// </summary>
    private void DrawLayer(DrawingContext dc, SnowLayer layer)
    {
        int columns = layer.Depth.Length;
        int needed = (int)Math.Ceiling(layer.Deepest) + 2;
        if (!_layerBitmaps.TryGetValue(layer, out var buffer) || buffer.Height < needed || buffer.Bitmap.PixelWidth != columns)
        {
            // A new layer, or one that outgrew its buffer (or resized): start it over, whole.
            int height = Math.Max(needed, buffer?.Height ?? 4);
            buffer = new LayerBitmap
            {
                Height = height,
                Bitmap = new WriteableBitmap(columns, height, 96, 96, PixelFormats.Pbgra32, null),
            };
            buffer.Pixels = new byte[columns * height * 4];
            _layerBitmaps[layer] = buffer;
            layer.MarkAllDirty();
        }

        if (layer.TakeDirty(out int from, out int to))
        {
            int x0 = Math.Clamp(from - layer.Left, 0, columns);
            int x1 = Math.Clamp(to - layer.Left, 0, columns);
            if (x1 > x0)
            {
                PaintColumns(layer, buffer, x0, x1);
                buffer.Bitmap.WritePixels(new Int32Rect(0, 0, columns, buffer.Height), buffer.Pixels, columns * 4, 0);
            }
        }

        dc.DrawImage(buffer.Bitmap, new Rect(layer.Left, layer.Top - buffer.Height, columns, buffer.Height));
    }

    private static void PaintColumns(SnowLayer layer, LayerBitmap buffer, int x0, int x1)
    {
        var pixels = buffer.Pixels;
        int height = buffer.Height;
        int stride = buffer.Bitmap.PixelWidth * 4;
        for (int x = x0; x < x1; x++)
        {
            double depth = layer.DepthAtColumn(x + layer.Left);
            double crest = height - depth; // in buffer rows; the last row is the one above the edge
            int first = (int)Math.Floor(crest);
            if (first < 0)
                first = 0;

            for (int y = 0; y < height; y++)
            {
                int i = y * stride + x * 4;
                if (y < first)
                {
                    pixels[i] = pixels[i + 1] = pixels[i + 2] = pixels[i + 3] = 0;
                    continue;
                }

                // The row the crest falls into is only partly covered; the rows below it fully.
                double coverage = y < crest ? Math.Clamp(y + 1 - crest, 0, 1) : 1;
                if (coverage <= 0 || depth < 0.02)
                {
                    pixels[i] = pixels[i + 1] = pixels[i + 2] = pixels[i + 3] = 0;
                    continue;
                }

                // 0 at the crest of the layer, 1 at the edge it lies on.
                double t = Math.Clamp((y + 0.5 - crest) / depth, 0, 1);
                (byte blue, byte green, byte red) = SnowColour(t, depth);
                byte alpha = (byte)Math.Round(coverage * 255);
                // Pbgra32 is premultiplied.
                pixels[i] = Mul(blue, alpha);
                pixels[i + 1] = Mul(green, alpha);
                pixels[i + 2] = Mul(red, alpha);
                pixels[i + 3] = alpha;
            }
        }

        static byte Mul(byte channel, byte alpha) => (byte)((channel * alpha + 127) / 255);
    }

    /// <summary>
    /// The colour of settled snow. <paramref name="t"/> runs from 0 at the crest of the layer to
    /// 1 at the edge it lies on: white above, shading towards a light cool grey at the base. A
    /// thin dusting has no body to shade and stays white.
    /// </summary>
    private static (byte Blue, byte Green, byte Red) SnowColour(double t, double depth)
    {
        double body = Math.Clamp((depth - 1.5) / 6.5, 0, 1);
        double s = Math.Clamp((t - 0.25) / 0.75, 0, 1);
        double shade = s * s * (3 - 2 * s) * body;
        return (
            Mix(255, ShadeBlue, shade),
            Mix(255, ShadeGreen, shade),
            Mix(255, ShadeRed, shade));

        static byte Mix(double white, double grey, double amount) => (byte)Math.Round(white + (grey - white) * amount);
    }

    private static void DrawSnowball(DrawingContext dc, SnowObject item)
    {
        double r = Math.Max(2, item.Radius);
        DrawEllipse(dc, SnowBrush, item.X, item.Y, r, r);
        DrawEllipse(dc, ShadeBrush, item.X - r * 0.25, item.Y - r * 0.3,
            r * 0.42, r * 0.25);

        if (item.StackLevel >= 1)
        {
            double upperR = r * 0.62;
            double upperY = item.Y - r * 1.2;
            DrawEllipse(dc, SnowBrush, item.X, upperY, upperR, upperR);
            DrawFace(dc, item.X, upperY, upperR);

            DrawEllipse(dc, CoalBrush, item.X, item.Y + r * 0.25,
                Math.Max(1, r * 0.09), Math.Max(1, r * 0.09));
            DrawEllipse(dc, CoalBrush, item.X, item.Y + r * 0.55,
                Math.Max(1, r * 0.09), Math.Max(1, r * 0.09));
        }

        if (item.StackLevel >= 2)
        {
            double topR = r * 0.42;
            double topY = item.Y - r * 2.05;
            DrawEllipse(dc, SnowBrush, item.X, topY, topR, topR);
            DrawFace(dc, item.X, topY, topR);
        }
    }

    private static void DrawFace(DrawingContext dc, double x, double y, double radius)
    {
        double eyeRadius = Math.Max(1, radius * 0.1);
        DrawEllipse(dc, CoalBrush, x - radius * 0.28, y - radius * 0.18,
            eyeRadius, eyeRadius);
        DrawEllipse(dc, CoalBrush, x + radius * 0.28, y - radius * 0.18,
            eyeRadius, eyeRadius);
        DrawEllipse(dc, CarrotBrush, x + radius * 0.42, y + radius * 0.05,
            radius * 0.34, Math.Max(1, radius * 0.11));
    }

    private static void DrawEllipse(
        DrawingContext dc,
        Brush brush,
        double x,
        double y,
        double radiusX,
        double radiusY)
    {
        dc.DrawEllipse(brush, null, new Point(x, y), radiusX, radiusY);
    }
}
