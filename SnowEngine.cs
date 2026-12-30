using System.Windows;

namespace WinSnowRoll;

/// <summary>
/// A landing surface: the top edge of a window, or the ground. Only the parts of the edge in
/// <see cref="Spans"/> can be seen and catch snow: whatever a window in front covers is left out,
/// so snow never gathers on a hidden edge and never lands behind a window in front of it.
/// </summary>
public readonly record struct DesktopSurface
{
    public DesktopSurface(
        IntPtr id,
        double left,
        double top,
        double right,
        double bottom,
        IReadOnlyList<(double From, double To)>? spans = null)
    {
        Id = id;
        Left = left;
        Top = top;
        Right = right;
        Bottom = bottom;
        Spans = spans ?? new[] { (left, right) };
    }

    public IntPtr Id { get; init; }
    public double Left { get; init; }
    public double Top { get; init; }
    public double Right { get; init; }
    public double Bottom { get; init; }

    /// <summary>The visible stretches of the top edge, left to right.</summary>
    public IReadOnlyList<(double From, double To)> Spans { get; init; }

    public bool Contains(double x)
    {
        foreach (var (from, to) in Spans)
        {
            if (x >= from && x <= to)
                return true;
        }
        return false;
    }
}

public sealed class FallingFlake
{
    public double X { get; set; }
    public double Y { get; set; }
    public double Vx { get; set; }
    public double Vy { get; set; }
    public double Radius { get; set; }
    public bool IsBurst { get; set; }
}

/// <summary>A snowball; with <see cref="StackLevel"/> 1 or 2, a two- or three-tier snowman.</summary>
public sealed class SnowObject
{
    public IntPtr SurfaceId { get; set; }
    /// <summary>The top edge of the surface the ball rests on, kept so a window that moves takes its balls with it — or drops them.</summary>
    public double SurfaceTop { get; set; }
    public bool Attached { get; set; }
    public bool Held { get; set; }
    public double X { get; set; }
    public double Y { get; set; }
    public double Radius { get; set; }
    public double Vx { get; set; }
    public double Vy { get; set; }
    public int StackLevel { get; set; }
    public DateTime LastInteraction { get; set; } = DateTime.MinValue;
}

public enum SnowCursorKind
{
    None,
    Snow,
    Snowball
}

/// <summary>
/// UI-thread snow simulation. Rendering reads these lists; no worker threads are used.
/// Settled snow is a <see cref="SnowLayer"/> per window edge — a depth per pixel column — so
/// what lands merges into one continuous layer instead of forming separate heaps.
/// </summary>
public sealed class SnowEngine
{
    public static readonly IntPtr GroundId = new(-1);

    private readonly SnowSettings _settings;
    private readonly Random _random = new();
    private readonly List<FallingFlake> _flakes = new();
    private readonly List<SnowObject> _objects = new(); // snowballs; settled snow lives in _layers
    private readonly List<SnowLayer> _layers = new();
    private List<DesktopSurface> _surfaces = new();

    // The application windows as (left, top, right, bottom). Snow lands on their top edges; a
    // flake that the wind drifts into the side of one, below that edge, is stopped there.
    private List<(double Left, double Top, double Right, double Bottom)> _walls = new();
    private double _screenWidth = 1920;
    private double _screenHeight = 1080;
    private double _wind;
    private double _windTarget;
    private double _windTimer;
    private bool _populated; // the screen has had its first full population of flakes
    private SnowObject? _hovered;
    private SnowLayer? _hoveredLayer;
    private const double DragVelocityWindow = 0.1;      // seconds of pointer motion that define a release
    private const double StationaryReleaseDelay = 0.08; // pointer still this long before release: no throw
    private const double SnowIdleMeltDelay = 60;        // seconds without fresh snow before a layer melts
    private const double SnowMeltRate = 0.15;           // pixels of depth per second
    private const double MeltStep = 0.25;               // melting advances in steps this long, so a layer is repainted a few times a second rather than every frame
    private const double BallMeltDelay = 5;             // seconds without interaction before a snowball melts
    private const double BallMeltRate = 0.25;
    private const double BreakSpeed = 1100;
    private const double FlakeGravity = 35;
    private const double BallGravity = 420;
    private const double HitPadding = 8;                // how far beyond the snow the pointer still finds it
    private const double ScoopHalfWidth = 14;           // picking snow up gathers it from this far around the pointer
    private const double Retained = 0.5;                // how much of the snow a ball takes up ends up in the ball
    private const double RollTaken = 0.9;               // the share of the snow in a rolling ball's path that it picks up, at growth rate 1
    private const double Sink = 0.3;                    // how far a resting ball sinks into the layer under it

    private readonly record struct DragSample(DateTime Time, double X, double Y);

    private readonly Queue<DragSample> _dragSamples = new();
    private SnowObject? _dragged;
    private Point _lastDragPoint;
    private Point _dragOffset;
    private DateTime _lastDragTime;
    private bool _enabled = true;

    public SnowEngine(SnowSettings settings) => _settings = settings;

    public IReadOnlyList<FallingFlake> Flakes => _flakes;
    public IReadOnlyList<SnowObject> Objects => _objects;
    public IReadOnlyList<SnowLayer> Layers => _layers;
    public bool IsEnabled => _enabled;
    public bool IsDragging => _dragged is not null;
    public bool WantsMouse => _dragged is not null || _hovered is not null || _hoveredLayer is not null;
    public bool HasVisibleSnow => _enabled && (_flakes.Count > 0 || _objects.Count > 0 || _layers.Count > 0);

    public SnowCursorKind CursorKind
    {
        get
        {
            if (_dragged is not null || _hovered is not null)
                return SnowCursorKind.Snowball;
            return _hoveredLayer is not null ? SnowCursorKind.Snow : SnowCursorKind.None;
        }
    }

    public void SetScreenSize(double width, double height)
    {
        _screenWidth = Math.Max(1, width);
        _screenHeight = Math.Max(1, height);
    }

    public void SetEnabled(bool enabled)
    {
        _enabled = enabled;
        if (!enabled)
            ClearAll();
    }

    public void Toggle() => SetEnabled(!_enabled);

    public void ClearSnow()
    {
        _objects.Clear();
        _layers.Clear();
        _hovered = null;
        _hoveredLayer = null;
        _dragged = null;
        _dragSamples.Clear();
    }

    public void ClearAll()
    {
        _flakes.Clear();
        ClearSnow();
        _populated = false;
    }

    /// <summary>
    /// Replaces the visible desktop surfaces. Snowballs and settled snow on a window that closed
    /// or whose edge moved drop off it. Snow on a stretch of edge that came to be covered by a
    /// window in front stays where it is, out of sight.
    /// </summary>
    public void SetSurfaces(IReadOnlyList<DesktopSurface> windows, DesktopSurface ground)
    {
        var newSurfaces = new List<DesktopSurface>(windows.Count + 1);
        newSurfaces.AddRange(windows);
        newSurfaces.Add(ground);
        newSurfaces.Sort((a, b) => a.Top.CompareTo(b.Top));
        _surfaces = newSurfaces;
        // The windows' sides are walls to falling snow; see UpdateFlakes.
        _walls = windows.Select(w => (w.Left, w.Top, w.Right, w.Bottom)).ToList();
        var byId = newSurfaces.ToDictionary(s => s.Id);

        foreach (var item in _objects.ToArray())
        {
            if (!item.Attached)
                continue;

            if (!byId.TryGetValue(item.SurfaceId, out var surface) ||
                Math.Abs(surface.Top - item.SurfaceTop) >= 1.5 ||
                !surface.Contains(item.X))
            {
                Detach(item);
            }
        }

        foreach (var layer in _layers.ToArray())
        {
            if (!byId.TryGetValue(layer.SurfaceId, out var surface) ||
                Math.Abs(surface.Top - layer.Top) >= 1.5)
            {
                DropLayer(layer);
                continue;
            }

            int left = (int)Math.Ceiling(surface.Left);
            int right = Math.Max(left + 1, (int)Math.Floor(surface.Right));
            if (left != layer.Left || right != layer.Right)
                layer.Resize(left, right);

            var spans = SnowLayer.ColumnSpans(surface, layer.Left);
            if (!layer.HasSpans(spans))
                layer.SetSpans(spans);
        }
    }

    public void Update(double deltaSeconds)
    {
        if (!_enabled)
            return;

        double dt = Math.Clamp(deltaSeconds, 0.001, 0.05);
        UpdateWind(dt);
        EnsureFlakeCount();
        UpdateFlakes(dt);
        UpdateObjects(dt);
        UpdateLayers(dt);
    }

    /// <summary>Lays snow along every edge at once.</summary>
    public void FillNow()
    {
        foreach (var surface in _surfaces)
        {
            int count = Math.Clamp((int)((surface.Right - surface.Left) / 24), 1, 120);
            for (int i = 0; i < count; i++)
            {
                double x = surface.Left + (i + _random.NextDouble()) * (surface.Right - surface.Left) / count;
                AddSnow(surface, x, 2.5);
            }
        }
    }

    public void UpdateHover(Point cursor)
    {
        _hovered = FindBall(cursor);
        _hoveredLayer = _hovered is null ? FindLayer(cursor) : null;
    }

    public bool MouseDown(Point cursor)
    {
        var ball = FindBall(cursor);
        if (ball is not null)
        {
            _dragOffset = new Point(ball.X - cursor.X, ball.Y - cursor.Y);
        }
        else
        {
            // Picking snow up gathers it into a snowball.
            var layer = FindLayer(cursor);
            if (layer is null)
                return false;
            ball = BallFromSnow(layer, cursor);
            if (ball is null)
                return false;
            _dragOffset = default;
        }

        _hovered = ball;
        _hoveredLayer = null;
        ball.Attached = false;
        ball.SurfaceId = IntPtr.Zero;
        ball.Held = true;
        ball.X = cursor.X + _dragOffset.X;
        ball.Y = cursor.Y + _dragOffset.Y;
        ball.LastInteraction = DateTime.UtcNow;

        _dragged = ball;
        _lastDragPoint = cursor;
        _lastDragTime = DateTime.UtcNow;
        _dragSamples.Clear();
        _dragSamples.Enqueue(new DragSample(_lastDragTime, cursor.X, cursor.Y));
        return true;
    }

    public void MouseMove(Point cursor)
    {
        if (_dragged is null)
        {
            UpdateHover(cursor);
            return;
        }

        DateTime now = DateTime.UtcNow;
        var ball = _dragged;
        ball.X = cursor.X + _dragOffset.X;
        ball.Y = cursor.Y + _dragOffset.Y;
        ball.Held = true;
        ball.LastInteraction = now;

        // Rolling over settled snow carries it over to the ball. What a column gives up depends
        // on how much of the way lay over it, not on how many mouse events the way came in.
        if (cursor.X != _lastDragPoint.X)
        {
            var layer = LayerUnderBall(ball);
            if (layer is not null)
            {
                double area = ScoopPath(
                    layer,
                    _lastDragPoint.X + _dragOffset.X,
                    ball.X,
                    Math.Max(ScoopHalfWidth, ball.Radius * 0.9),
                    _settings.SnowballGrowthRate);
                ball.Radius = Math.Min(
                    _settings.MaxSnowballSize,
                    Math.Sqrt(ball.Radius * ball.Radius + Retained * area / Math.PI));
            }
        }

        _dragSamples.Enqueue(new DragSample(now, cursor.X, cursor.Y));
        _lastDragPoint = cursor;
        _lastDragTime = now;
    }

    public bool MouseUp(Point cursor)
    {
        if (_dragged is null)
            return false;

        var item = _dragged;
        _dragged = null;
        item.Held = false;

        var (vx, vy) = ReleaseVelocity(DateTime.UtcNow);
        if (Math.Sqrt(vx * vx + vy * vy) > BreakSpeed)
            BreakSnowball(item, vx, vy);
        else
            DropSnowball(item, vx, vy);

        _dragSamples.Clear();
        UpdateHover(cursor);
        return true;
    }

    /// <summary>Mouse capture was lost mid-drag: drop the ball where it is, without a throw.</summary>
    public void CaptureLost()
    {
        if (_dragged is null)
            return;

        var item = _dragged;
        _dragged = null;
        item.Held = false;
        _dragSamples.Clear();
        DropSnowball(item, 0, 0);
    }

    /// <summary>
    /// Velocity over the last DragVelocityWindow of pointer motion. Raw per-event velocity is
    /// unusable (a 1000 Hz mouse reports thousands of px/s during a normal drag), and a pointer
    /// that stopped before the release must not throw at all.
    /// </summary>
    private (double Vx, double Vy) ReleaseVelocity(DateTime now)
    {
        if ((now - _lastDragTime).TotalSeconds > StationaryReleaseDelay)
            return (0, 0);

        while (_dragSamples.Count > 2 && (now - _dragSamples.Peek().Time).TotalSeconds > DragVelocityWindow)
            _dragSamples.Dequeue();

        DragSample oldest = _dragSamples.Peek();
        DragSample newest = _dragSamples.Last();
        double seconds = (newest.Time - oldest.Time).TotalSeconds;
        if (seconds < 0.016)
            return (0, 0);

        return ((newest.X - oldest.X) / seconds, (newest.Y - oldest.Y) / seconds);
    }

    private void UpdateWind(double dt)
    {
        _windTimer -= dt;
        if (_windTimer <= 0)
        {
            _windTarget = _settings.WindEnabled
                ? (_random.NextDouble() * 2 - 1) * _settings.WindStrength
                : 0;
            _windTimer = 0.8 + _random.NextDouble() * 2.5;
        }

        _wind += (_windTarget - _wind) * Math.Min(1, dt * 2);
    }

    private void EnsureFlakeCount()
    {
        int target = Math.Max(0, (int)_settings.FlakeAmount);
        int ambientCount = _flakes.Count(flake => !flake.IsBurst);

        while (ambientCount > target)
        {
            int index = _flakes.FindLastIndex(flake => !flake.IsBurst);
            if (index < 0)
                break;
            _flakes.RemoveAt(index);
            ambientCount--;
        }

        int toAdd = Math.Min(target - ambientCount, 8);
        for (int i = 0; i < toAdd; i++)
        {
            double radius = Math.Max(0.8, _settings.FlakeSize * (0.6 + _random.NextDouble() * 0.8));
            // Flakes only ever enter from the top edge: nothing pops into view, and nothing falls
            // in front of a window it should have landed on. Until the screen has its first full
            // population they start spread over a screen's height above that edge, as if it had
            // been snowing there all along, so the first ones arrive in a steady stream; later
            // ones start just above it.
            double reach = _populated ? 20 : _screenHeight;
            // Above the highest top edge too, should one lie above the screen: a flake that
            // started below such an edge would fall in front of the window instead of landing.
            double ceiling = _surfaces.Aggregate(0.0, (highest, s) => Math.Min(highest, s.Top));
            _flakes.Add(new FallingFlake
            {
                X = _random.NextDouble() * _screenWidth,
                Y = ceiling - radius - _random.NextDouble() * reach,
                Vx = (_random.NextDouble() - 0.5) * 12,
                Vy = _settings.FallSpeed * (0.7 + _random.NextDouble() * 0.6),
                Radius = radius,
                IsBurst = false
            });
        }

        if (target > 0 && ambientCount + toAdd >= target)
            _populated = true;
    }

    private void UpdateFlakes(double dt)
    {
        DateTime now = DateTime.UtcNow;
        for (int i = _flakes.Count - 1; i >= 0; i--)
        {
            var flake = _flakes[i];
            double oldX = flake.X;
            double oldY = flake.Y;
            double oldEdge = flake.Y + flake.Radius;
            flake.Vy = Math.Min(flake.Vy + FlakeGravity * dt, _settings.FallSpeed * 2.5 + 100);
            flake.X += (flake.Vx + _wind) * dt;
            flake.Y += flake.Vy * dt;

            // A flake that drifts into the side of a window, under its top edge, would go on
            // falling in front of the window. The side is a wall: it stays outside and slides
            // down along it until the wind lets go. Flakes that started inside a window (a
            // burst from a moved edge) are not touched.
            if (InsideAWall(flake.X, flake.Y) && !InsideAWall(oldX, oldY))
                flake.X = oldX;

            // The flake's old centre lets the rule land a flake that arrives already within the
            // snow on an edge, below its surface: as the engine does for a ball set down on it.
            var surface = FindSurfaceCrossing(flake.X, oldEdge, flake.Y + flake.Radius, oldY);
            if (surface is not null)
            {
                AddSnow(surface.Value, flake.X, 1, now);
                _flakes.RemoveAt(i);
                continue;
            }

            if (flake.Y - flake.Radius > _screenHeight + 30 ||
                flake.X < -80 || flake.X > _screenWidth + 80)
            {
                _flakes.RemoveAt(i);
            }
        }
    }

    /// <summary>Whether a point lies within an application window, below its top edge.</summary>
    private bool InsideAWall(double x, double y)
    {
        foreach (var (left, top, right, bottom) in _walls)
        {
            if (x >= left && x < right && y >= top && y < bottom)
                return true;
        }

        return false;
    }

    private void UpdateObjects(double dt)
    {
        DateTime now = DateTime.UtcNow;
        for (int i = _objects.Count - 1; i >= 0; i--)
        {
            var item = _objects[i];
            if (item.Held)
                continue;

            if (!item.Attached)
            {
                double oldEdge = item.Y + item.Radius;
                double oldY = item.Y;
                item.Vy += BallGravity * dt;
                item.Y += item.Vy * dt;
                item.X += item.Vx * dt;

                var surface = FindSurfaceCrossing(item.X, oldEdge, item.Y + item.Radius, oldY, Sink);
                if (surface is not null)
                {
                    item.Attached = true;
                    item.SurfaceId = surface.Value.Id;
                    item.SurfaceTop = surface.Value.Top;
                    item.Y = RestingY(surface.Value.Top, item.X, item.Radius);
                    item.Vx = 0;
                    item.Vy = 0;
                }
                else if (item.Y > _screenHeight + 100)
                {
                    _objects.RemoveAt(i);
                }
            }
            else
            {
                // A resting ball follows the snow under it as it builds up or melts away.
                double rest = RestingY(item.SurfaceTop, item.X, item.Radius);
                if (Math.Abs(rest - item.Y) > 0.25)
                    item.Y = rest;

                // Balls that are left alone melt away.
                if ((now - item.LastInteraction).TotalSeconds > BallMeltDelay)
                {
                    item.Radius -= BallMeltRate * dt;
                    if (item.Radius < 3)
                    {
                        _objects.RemoveAt(i);
                        SpawnBurst(item.X, item.Y, Math.Max(2, item.Radius), 4);
                    }
                }
            }
        }
    }

    /// <summary>A layer in steps a few times a second: steep parts settle, and a layer that has received nothing for a while melts.</summary>
    private void UpdateLayers(double dt)
    {
        DateTime now = DateTime.UtcNow;
        for (int i = _layers.Count - 1; i >= 0; i--)
        {
            var layer = _layers[i];
            bool melting = (now - layer.LastLanding).TotalSeconds > SnowIdleMeltDelay;
            layer.SettleClock += dt;
            if (layer.SettleClock < MeltStep)
                continue;

            double step = layer.SettleClock * SnowMeltRate;
            layer.SettleClock = 0;
            bool slumped = layer.Settle();
            bool melted = false;
            if (melting)
            {
                var depth = layer.Depth;
                for (int c = 0; c < depth.Length; c++)
                    depth[c] = Math.Max(0, depth[c] - step);
                layer.RefreshDeepest();
                melted = true;
            }

            if (slumped || melted)
                layer.Touch(layer.Left, layer.Right);

            if (melted && layer.Deepest < 0.05)
            {
                // What is left is not worth drawing. Melted snow is gone; it does not fall.
                _layers.RemoveAt(i);
                if (ReferenceEquals(_hoveredLayer, layer))
                    _hoveredLayer = null;
            }
        }
    }

    /// <summary>Where a ball of <paramref name="radius"/> rests on an edge at <paramref name="top"/>: on the snow there, sunk a little way into it.</summary>
    private double RestingY(double top, double x, double radius)
    {
        double snow = 0;
        foreach (var layer in _layers)
        {
            if (Math.Abs(layer.Top - top) < 1.5)
            {
                snow = layer.DepthAt(x);
                break;
            }
        }
        return top - snow * (1 - Sink) - radius;
    }

    private double SnowDepth(IntPtr surfaceId, double x)
    {
        foreach (var layer in _layers)
        {
            if (layer.SurfaceId == surfaceId)
                return layer.DepthAt(x);
        }
        return 0;
    }

    /// <summary>
    /// The surface a falling thing lands on: the topmost one at <paramref name="x"/>. It lands
    /// when its lower edge reaches the snow lying there between <paramref name="oldEdge"/> and
    /// <paramref name="newEdge"/> — or, let go already overlapping that snow with its centre
    /// (<paramref name="oldCentre"/>) still above the edge itself, at once: a ball set down on a
    /// ledge rests on it instead of dropping through it, however far it was pressed into the snow.
    /// It settles <paramref name="sink"/> of the layer's depth into it.
    /// </summary>
    private DesktopSurface? FindSurfaceCrossing(
        double x,
        double oldEdge,
        double newEdge,
        double oldCentre = double.NaN,
        double sink = 0)
    {
        DesktopSurface? best = null;
        double bestLevel = double.PositiveInfinity;
        foreach (var surface in _surfaces)
        {
            if (!surface.Contains(x))
                continue;

            double level = surface.Top - SnowDepth(surface.Id, x) * (1 - sink);
            bool reached = oldEdge <= level && newEdge >= level;
            bool overlapping = oldEdge > level && oldCentre <= surface.Top;
            if (!(reached || overlapping) || level >= bestLevel)
                continue;

            best = surface;
            bestLevel = level;
        }
        return best;
    }

    /// <summary>
    /// Snow lands on a surface at <paramref name="x"/>: a wide, low bump. Where a snowball is
    /// resting, it lands on the ball instead and makes that grow a little.
    /// </summary>
    private void AddSnow(DesktopSurface surface, double x, double amount, DateTime? landingAt = null)
    {
        DateTime now = landingAt ?? DateTime.UtcNow;
        x = Math.Clamp(x, surface.Left, surface.Right);

        SnowObject? onBall = null;
        for (int i = _objects.Count - 1; i >= 0; i--)
        {
            var candidate = _objects[i];
            if (candidate.Attached && !candidate.Held &&
                candidate.SurfaceId == surface.Id &&
                Math.Abs(candidate.X - x) <= Math.Max(10, candidate.Radius * 0.8))
            {
                onBall = candidate;
                break;
            }
        }

        if (onBall is not null)
        {
            onBall.Radius = Math.Min(
                _settings.MaxSnowballSize,
                onBall.Radius + _settings.SnowballGrowthRate * amount * 0.15);
            onBall.LastInteraction = now;
            return;
        }

        var layer = LayerFor(surface, now);
        double peak = _settings.BuildUpSpeed * amount;
        double maxDepth = _settings.MaxPileHeight;
        int centre = (int)Math.Round(x);
        int spread = (int)SnowLayer.Spread;
        double reached = 0;
        for (int dx = -spread; dx <= spread; dx++)
        {
            int col = centre + dx - layer.Left;
            if ((uint)col >= (uint)layer.Depth.Length || !layer.Covers(col))
                continue;
            double u = (double)dx / SnowLayer.Spread;
            double bump = 1 - u * u;
            layer.Depth[col] = Math.Min(maxDepth, layer.Depth[col] + peak * bump * bump);
            reached = Math.Max(reached, layer.Depth[col]);
        }

        layer.LastLanding = now;
        layer.Deepest = Math.Max(layer.Deepest, reached);
        layer.Touch(centre - spread, centre + spread + 1);
    }

    /// <summary>The layer on a surface, created on first use.</summary>
    private SnowLayer LayerFor(DesktopSurface surface, DateTime now)
    {
        foreach (var layer in _layers)
        {
            if (layer.SurfaceId == surface.Id && Math.Abs(layer.Top - surface.Top) < 1.5)
                return layer;
        }

        var created = new SnowLayer(surface) { LastLanding = now };
        _layers.Add(created);
        return created;
    }

    /// <summary>The edge is gone or moved: its snow comes down as a burst of flakes.</summary>
    private void DropLayer(SnowLayer layer)
    {
        _layers.Remove(layer);
        if (ReferenceEquals(_hoveredLayer, layer))
            _hoveredLayer = null;

        int count = Math.Clamp((int)(layer.Area / 150), 2, 40);
        for (int i = 0; i < count && _flakes.Count < 1200; i++)
        {
            _flakes.Add(new FallingFlake
            {
                X = _random.NextDouble() * (layer.Right - layer.Left) + layer.Left,
                // Below where the edge was, so that it falls onto whatever is under that, not
                // back onto an edge at the same height.
                Y = layer.Top + 2,
                Vx = (_random.NextDouble() - 0.5) * 60,
                Vy = 10 + _random.NextDouble() * 50,
                Radius = 1.5 + _random.NextDouble() * 2,
                IsBurst = true
            });
        }
    }

    /// <summary>Scoops up the snow around a point and makes a held snowball of it.</summary>
    private SnowObject? BallFromSnow(SnowLayer layer, Point cursor)
    {
        double area = ScoopAll(layer, cursor.X, ScoopHalfWidth);
        if (area <= 0)
            return null;

        var ball = new SnowObject
        {
            X = cursor.X,
            Y = cursor.Y,
            Radius = Math.Max(4, Math.Sqrt(Retained * area / Math.PI)),
            LastInteraction = DateTime.UtcNow
        };
        _objects.Add(ball);
        TrimObjects();
        return ball;
    }

    /// <summary>Takes all the snow around <paramref name="x"/> on a layer, within <paramref name="halfWidth"/>: everything under the centre, smoothly nothing at the rim.</summary>
    private double ScoopAll(SnowLayer layer, double x, double halfWidth)
    {
        int from = (int)Math.Floor(x - halfWidth);
        int to = (int)Math.Ceiling(x + halfWidth);
        return TakeFrom(layer, from, to, (col, lying) =>
        {
            double u = (col + 0.5 - x) / halfWidth;
            return Math.Abs(u) < 1 ? lying * (1 - u * u) : 0;
        });
    }

    /// <summary>
    /// The snow a ball picks up rolling along a layer from <paramref name="from"/> to <paramref name="to"/>
    /// (ball centres, x only), its scoop reaching <paramref name="halfWidth"/> either side. A column
    /// gives up a share of what lies on it that grows with the part of the way within
    /// <paramref name="halfWidth"/> of it, weighted 1 - u² by the offset u: so a ball that passes a
    /// column from rim to rim takes <see cref="RollTaken"/> of it (at growth rate 1) in that one
    /// pass, however the way was split into mouse events.
    /// </summary>
    private double ScoopPath(SnowLayer layer, double from, double to, double halfWidth, double growth)
    {
        double start = Math.Min(from, to);
        double end = Math.Max(from, to);
        int first = (int)Math.Floor(start - halfWidth);
        int last = (int)Math.Ceiling(end + halfWidth);
        // A full pass keeps a column under the ball for the integral of 1 - u² over -1..1, in
        // units of halfWidth: 4/3.
        double rate = growth * -Math.Log(1 - RollTaken) / (4.0 / 3.0);
        static double Integral(double u) => u - u * u * u / 3;

        return TakeFrom(layer, first, last, (col, lying) =>
        {
            double centre = col + 0.5;
            double low = Math.Max(-1, (start - centre) / halfWidth);
            double high = Math.Min(1, (end - centre) / halfWidth);
            if (low >= high)
                return 0;
            return lying * (1 - Math.Exp(-rate * (Integral(high) - Integral(low))));
        });
    }

    /// <summary>Takes snow out of the columns <c>[from, to]</c> of a layer: at each, what <paramref name="take"/> says for the column and the depth lying there.</summary>
    private static double TakeFrom(SnowLayer layer, int from, int to, Func<int, double, double> take)
    {
        double taken = 0;
        for (int col = from; col <= to; col++)
        {
            int i = col - layer.Left;
            if ((uint)i >= (uint)layer.Depth.Length || !layer.Covers(i))
                continue;
            double lying = layer.Depth[i];
            if (lying <= 0)
                continue;

            double amount = Math.Clamp(take(col, lying), 0, lying);
            if (amount <= 0)
                continue;

            layer.Depth[i] = lying - amount;
            taken += amount;
        }

        layer.RefreshDeepest();
        layer.Touch(from, to + 1);
        return taken;
    }

    private void TrimObjects()
    {
        while (_objects.Count > 350)
        {
            int index = _objects.FindIndex(item => !item.Held);
            if (index < 0)
                break;
            _objects.RemoveAt(index);
        }
    }

    /// <summary>The edge a snowball rested on is gone or moved: the ball drops.</summary>
    private void Detach(SnowObject item)
    {
        item.Attached = false;
        item.SurfaceId = IntPtr.Zero;
        item.Vx = (_random.NextDouble() - 0.5) * 40;
        item.Vy = 20;
    }

    private SnowObject? FindBall(Point cursor)
    {
        for (int i = _objects.Count - 1; i >= 0; i--)
        {
            var item = _objects[i];
            // A stacked snowman is drawn with its tiers above the base ball (see SnowCanvas),
            // so those tiers are hit targets too.
            double r = Math.Max(2, item.Radius);
            if (HitsSnowball(cursor, item.X, item.Y, r + HitPadding) ||
                (item.StackLevel >= 1 && HitsSnowball(cursor, item.X, item.Y - r * 1.2, r * 0.62 + HitPadding)) ||
                (item.StackLevel >= 2 && HitsSnowball(cursor, item.X, item.Y - r * 2.05, r * 0.42 + HitPadding)))
                return item;
        }
        return null;
    }

    private static bool HitsSnowball(Point cursor, double x, double y, double reach)
    {
        double dx = cursor.X - x;
        double dy = cursor.Y - y;
        return dx * dx + dy * dy <= reach * reach;
    }

    /// <summary>The layer of snow under a point: within a few pixels of it where it is thin.</summary>
    private SnowLayer? FindLayer(Point cursor)
    {
        foreach (var layer in _layers)
        {
            double depth = layer.DepthAt(cursor.X);
            if (depth > 0.25 &&
                cursor.Y <= layer.Top + HitPadding &&
                cursor.Y >= layer.Top - depth - HitPadding)
            {
                return layer;
            }
        }
        return null;
    }

    /// <summary>The layer a ball is touching, if any.</summary>
    private SnowLayer? LayerUnderBall(SnowObject ball)
    {
        foreach (var layer in _layers)
        {
            if (layer.DepthAt(ball.X) > 0.25 &&
                ball.Y + ball.Radius >= layer.Top - HitPadding &&
                ball.Y - ball.Radius <= layer.Top + 2)
            {
                return layer;
            }
        }
        return null;
    }

    private SnowObject? FindStackTarget(SnowObject item)
    {
        foreach (var candidate in _objects)
        {
            if (candidate == item || candidate.Held || candidate.StackLevel >= 2)
                continue;

            double dx = candidate.X - item.X;
            double dy = candidate.Y - item.Y;
            double reach = candidate.Radius + item.Radius + 12;
            if (dx * dx + dy * dy <= reach * reach)
                return candidate;
        }
        return null;
    }

    private void DropSnowball(SnowObject item, double vx, double vy)
    {
        item.LastInteraction = DateTime.UtcNow;
        var target = FindStackTarget(item);
        if (target is not null)
        {
            target.StackLevel = Math.Min(2, target.StackLevel + 1);
            target.Radius = Math.Max(target.Radius, item.Radius * 0.85);
            target.LastInteraction = DateTime.UtcNow;
            _objects.Remove(item);
            return;
        }

        item.Attached = false;
        item.SurfaceId = IntPtr.Zero;
        item.Vx = Math.Clamp(vx * 0.15, -250, 250);
        item.Vy = Math.Clamp(vy * 0.15, -250, 250);
    }

    private void BreakSnowball(SnowObject item, double vx, double vy)
    {
        _objects.Remove(item);
        SpawnBurst(item.X, item.Y, item.Radius, 12, vx * 0.15, vy * 0.15);
    }

    private void SpawnBurst(
        double x,
        double y,
        double radius,
        int count,
        double baseVx = 0,
        double baseVy = 0)
    {
        for (int i = 0; i < count && _flakes.Count < 1200; i++)
        {
            _flakes.Add(new FallingFlake
            {
                X = x + (_random.NextDouble() - 0.5) * radius * 2,
                Y = y + (_random.NextDouble() - 0.5) * radius * 2,
                Vx = baseVx + (_random.NextDouble() - 0.5) * 100,
                Vy = baseVy + _random.NextDouble() * 80,
                Radius = Math.Max(1, radius * (0.15 + _random.NextDouble() * 0.25)),
                IsBurst = true
            });
        }
    }
}
