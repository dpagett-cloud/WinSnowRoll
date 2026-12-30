namespace WinSnowRoll;

/// <summary>
/// Snow lying along the top edge of one window: how deep it is at every pixel column. Every
/// flake that lands spreads into a wide, low bump, so neighbouring landings merge into one
/// continuous, gently undulating layer — the way snow settles along a ledge rather than in
/// separate heaps.
/// </summary>
public sealed class SnowLayer
{
    /// <summary>How far one landing spreads along the edge, either side, in pixels.</summary>
    public const double Spread = 44;

    /// <summary>The layer rounds off over this many columns before the ends of the edge.</summary>
    public const double EndRounding = 10;

    /// <summary>Snow keeps no cliff: where the layer is steeper than this many pixels per column, the excess slides into the lower neighbour.</summary>
    public const double Slope = 1.0;

    // The visible stretches of the edge as column ranges [From, To). The columns between them
    // lie behind a window in front: they get no snow, and whatever they hold is not shown.
    private List<(int From, int To)> _spans;

    internal SnowLayer(DesktopSurface surface)
    {
        SurfaceId = surface.Id;
        Top = surface.Top;
        Left = (int)Math.Ceiling(surface.Left);
        Depth = new double[Math.Max(1, (int)Math.Floor(surface.Right) - Left)];
        _spans = ColumnSpans(surface, Left);
    }

    /// <summary>
    /// A surface's visible stretches as whole columns of a layer that starts at
    /// <paramref name="layerLeft"/>, sorted and without touching neighbours. Empty when a window
    /// in front covers the whole edge.
    /// </summary>
    internal static List<(int From, int To)> ColumnSpans(DesktopSurface surface, int layerLeft)
    {
        var spans = new List<(int From, int To)>();
        foreach (var (from, to) in surface.Spans)
        {
            int start = (int)Math.Ceiling(from) - layerLeft;
            int end = (int)Math.Floor(to) - layerLeft;
            if (start >= end)
                continue;
            if (spans.Count > 0 && start <= spans[^1].To)
                spans[^1] = (spans[^1].From, Math.Max(spans[^1].To, end));
            else
                spans.Add((start, end));
        }

        return spans;
    }

    public IntPtr SurfaceId { get; }

    /// <summary>The edge the snow lies on: the first row below it.</summary>
    public double Top { get; }

    /// <summary>The x of the first column of <see cref="Depth"/>.</summary>
    public int Left { get; private set; }

    /// <summary>The depth of snow per pixel column, before the rounding at the ends of the edge.</summary>
    public double[] Depth { get; private set; }

    public int Right => Left + Depth.Length;

    /// <summary>The greatest depth anywhere on the layer.</summary>
    public double Deepest { get; internal set; }

    /// <summary>The snow on the edge, in square pixels.</summary>
    public double Area => Depth.Sum();

    /// <summary>When the last flake landed on it; melting starts a while after that.</summary>
    public DateTime LastLanding { get; internal set; } = DateTime.UtcNow;

    internal double SettleClock { get; set; }

    // The columns changed since the layer was last painted, as [DirtyFrom, DirtyTo).
    internal int DirtyFrom { get; private set; }
    internal int DirtyTo { get; private set; }

    /// <summary>Whether column <c>col</c> (an index into <see cref="Depth"/>) is on a visible part of the edge.</summary>
    internal bool Covers(int col)
    {
        foreach (var (from, to) in _spans)
        {
            if (col >= from && col < to)
                return true;
        }
        return false;
    }

    /// <summary>The depth shown at <paramref name="x"/>: rounded away over the last columns before either end.</summary>
    public double DepthAt(double x) => DepthAtColumn((int)Math.Floor(x));

    public double DepthAtColumn(int x)
    {
        int col = x - Left;
        if ((uint)col >= (uint)Depth.Length || !Covers(col))
            return 0; // not on the edge, or behind a window in front
        double raw = Depth[col];
        if (raw <= 0)
            return 0;
        double toEnd = Depth.Length - col; // the far end of the edge, unless a span ends sooner
        foreach (var (from, to) in _spans)
        {
            if (col >= from && col < to)
            {
                toEnd = Math.Min(col - from + 1, to - col);
                break;
            }
        }
        double t = Math.Min(1, toEnd / EndRounding);
        return raw * t * t * (3 - 2 * t);
    }

    internal bool HasSpans(List<(int From, int To)> spans) =>
        _spans.Count == spans.Count && !_spans.Where((span, i) => span != spans[i]).Any();

    /// <summary>
    /// What of the edge is visible changed: the snow on stretches that came to be covered stays
    /// where it is, out of sight, for when they are uncovered again.
    /// </summary>
    internal void SetSpans(List<(int From, int To)> spans)
    {
        _spans = spans;
        Touch(Left, Right);
    }

    /// <summary>The window's edge moved or resized: keep the snow that is still on it.</summary>
    internal void Resize(int left, int right)
    {
        var depth = new double[Math.Max(1, right - left)];
        int offset = Left - left; // where the old first column now lies
        int count = Math.Min(Depth.Length - Math.Max(0, -offset), depth.Length - Math.Max(0, offset));
        if (count > 0)
            Array.Copy(Depth, Math.Max(0, -offset), depth, Math.Max(0, offset), count);
        Touch(Math.Min(Left, left), Math.Max(Right, right));
        _spans = _spans
            .Select(span => (Math.Max(0, span.From + offset), Math.Min(depth.Length, span.To + offset)))
            .Where(span => span.Item1 < span.Item2)
            .ToList();
        Left = left;
        Depth = depth;
        RefreshDeepest();
    }

    internal void RefreshDeepest()
    {
        double deepest = 0;
        foreach (double d in Depth)
            deepest = Math.Max(deepest, d);
        Deepest = deepest;
    }

    /// <summary>
    /// One settling step: wherever the layer is steeper than <see cref="Slope"/> pixels per column —
    /// after snow was scooped out of it or a ball rolled through —, half the excess moves into the
    /// lower neighbour, in a pass each way, within each visible stretch of the edge. The amount of
    /// snow is kept; only cliffs and spikes go.
    /// </summary>
    internal bool Settle()
    {
        bool moved = false;
        var depth = Depth;
        foreach (var (from, to) in _spans)
        {
            for (int i = from; i + 1 < to; i++)
                Slide(ref depth[i], ref depth[i + 1]);
            for (int i = to - 1; i > from; i--)
                Slide(ref depth[i], ref depth[i - 1]);
        }
        if (moved)
            RefreshDeepest();
        return moved;

        void Slide(ref double higher, ref double lower)
        {
            double excess = higher - lower - Slope;
            if (excess <= 0.01)
                return;
            double half = excess * 0.5;
            higher -= half;
            lower += half;
            moved = true;
        }
    }

    /// <summary>Notes that the columns in <c>[from, to)</c> changed.</summary>
    internal void Touch(int from, int to)
    {
        if (DirtyFrom < DirtyTo)
        {
            DirtyFrom = Math.Min(DirtyFrom, from);
            DirtyTo = Math.Max(DirtyTo, to);
        }
        else
        {
            DirtyFrom = from;
            DirtyTo = to;
        }
    }

    internal void MarkAllDirty() => Touch(Left, Right);

    /// <summary>Takes the range of columns changed since the last call.</summary>
    internal bool TakeDirty(out int from, out int to)
    {
        from = DirtyFrom;
        to = DirtyTo;
        bool any = from < to;
        DirtyFrom = 0;
        DirtyTo = 0;
        return any;
    }
}
