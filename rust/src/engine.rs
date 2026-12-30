//! The snow simulation: falling flakes, the snow that settles along window edges, snowballs,
//! stacking, and the pointer interaction.
//!
//! A port of the C# `SnowEngine` with the evaluation's fixes applied, and settled snow modelled
//! differently: as a depth profile along each edge (see `Blanket`) rather than as a row of
//! separate heaps. Every flake that lands spreads into a wide, low, soft bump, so neighbouring
//! landings merge into one continuous, gently undulating layer — the way snow settles along a
//! ledge. Time is passed in explicitly, so the whole thing is unit-testable.

use std::collections::VecDeque;
use std::f32::consts::PI;

use crate::geom::{merge_rects, RectI};
use crate::raster::{fill_ellipse, fill_snow_layer, DARK_ORANGE, DARK_SLATE_GRAY, LIGHT_GRAY, WHITE};
use crate::settings::Settings;

pub const GROUND_ID: usize = usize::MAX;
pub const MAX_FLAKES: usize = 1500;
pub const MAX_OBJECTS: usize = 500;

const DRAG_VELOCITY_WINDOW: f64 = 0.1;
const STATIONARY_RELEASE_DELAY: f64 = 0.08;
/// Settled snow that has received nothing for this long starts to melt.
const SNOW_IDLE_MELT_DELAY: f64 = 60.0;
const SNOW_MELT_RATE: f32 = 0.15;
/// Melting advances in steps this long, so that a long edge is repainted a few times a second
/// while it melts instead of every frame. Settling (see `SNOW_SLOPE`) uses the same step.
const MELT_STEP: f32 = 0.25;
/// Snow keeps no cliff: where the layer is steeper than this many pixels per column — after snow
/// was scooped out of it or a ball rolled through —, the excess slides into the lower neighbour
/// until it lies at its angle of repose.
const SNOW_SLOPE: f32 = 1.0;
const BALL_MELT_DELAY: f64 = 5.0;
const BALL_MELT_RATE: f32 = 0.25;
const BREAK_SPEED: f32 = 1100.0;
const FLAKE_GRAVITY: f32 = 35.0;
const BALL_GRAVITY: f32 = 420.0;
const HIT_PADDING: f32 = 8.0;
/// How far a flake can reach from its centre, rim and anti-aliasing included. Flake radii are
/// kept below it, which is what lets `draw_region` skip flakes by their centres alone.
const FLAKE_REACH: f32 = 40.0;
/// How far one landing spreads along the edge (its half-width, in pixels). Wide and low, so
/// that neighbouring landings merge into one layer instead of forming separate heaps.
const SNOW_SPREAD: f32 = 44.0;
const SNOW_SPREAD_I: i32 = 44;
/// The last columns before the end of a visible stretch of edge round off over this distance,
/// so the layer ends in a shoulder instead of a cliff.
const SNOW_END_ROUNDING: f32 = 10.0;
/// Picking snow up gathers it from this far around the pointer.
const SCOOP_HALF_WIDTH: f32 = 14.0;
/// How much of the snow a ball takes up ends up in the ball; the rest is lost on the way.
const RETAINED: f32 = 0.5;
/// The share of the snow lying in a rolling ball's path that it picks up, however fast or slowly
/// it is dragged.
const ROLL_TAKEN: f32 = 0.9;
/// How far a resting snowball sinks into the layer it lands on, as a share of the layer's depth.
const SINK: f32 = 0.3;

/// A landing surface: the visible top edge of a window, or the ground.
#[derive(Clone, Debug, PartialEq)]
pub struct Surface {
    /// The window's handle, so snow can stay attached across refreshes; `GROUND_ID` for the fallback ground.
    pub id: usize,
    pub top: f32,
    /// The parts of the top edge not covered by windows higher in the z-order.
    pub spans: Vec<(f32, f32)>,
}

impl Surface {
    pub fn contains(&self, x: f32) -> bool {
        self.spans.iter().any(|s| x >= s.0 && x <= s.1)
    }

    /// The nearest point of the edge to `x`.
    pub fn clamp(&self, x: f32) -> f32 {
        let mut best = x;
        let mut best_distance = f32::INFINITY;
        for (left, right) in &self.spans {
            let candidate = x.clamp(*left, *right);
            let distance = (candidate - x).abs();
            if distance < best_distance {
                best_distance = distance;
                best = candidate;
            }
        }
        best
    }
}

/// The spans as whole pixel columns, sorted and without touching neighbours.
fn column_spans(spans: &[(f32, f32)]) -> Vec<(i32, i32)> {
    let mut columns: Vec<(i32, i32)> = spans.iter().map(|&(l, r)| (l.ceil() as i32, r.floor() as i32)).filter(|&(l, r)| l < r).collect();
    columns.sort_unstable();
    let mut merged: Vec<(i32, i32)> = Vec::with_capacity(columns.len());
    for (l, r) in columns {
        match merged.last_mut() {
            Some(last) if l <= last.1 => last.1 = last.1.max(r),
            _ => merged.push((l, r)),
        }
    }
    merged
}

/// xorshift64*: small, fast, and all the randomness snow needs.
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(seed | 1)
    }

    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// Uniform in [0, 1).
    pub fn unit(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 / 16_777_216.0
    }

    pub fn between(&mut self, low: f32, high: f32) -> f32 {
        low + (high - low) * self.unit()
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Flake {
    pub x: f32,
    pub y: f32,
    pub vx: f32,
    pub vy: f32,
    pub radius: f32,
    pub is_burst: bool,
}

/// A snowball; with `stack_level` 1 or 2, a two- or three-tier snowman.
#[derive(Clone, Copy, Debug)]
pub struct Snowball {
    pub id: u32,
    pub surface_id: usize,
    pub attached: bool,
    pub held: bool,
    pub x: f32,
    pub y: f32,
    pub radius: f32,
    pub vx: f32,
    pub vy: f32,
    pub stack_level: u8,
    pub last_interaction: f64,
    /// Redraw its previous and current bounds at the end of the frame.
    pub dirty: bool,
    pub prev_rect: RectI,
}

/// Snow lying along the visible top edge of one window: how deep it is at every pixel column.
#[derive(Clone, Debug)]
pub struct Blanket {
    surface_id: usize,
    /// The edge: the first row *below* the snow.
    base_y: i32,
    /// The first column of `depth`; the profile covers `[left, left + depth.len())`.
    left: i32,
    /// The depth per column, before the rounding at the ends of the visible stretches.
    depth: Vec<f32>,
    /// The parts of the edge not hidden behind windows in front, as column ranges.
    spans: Vec<(i32, i32)>,
    /// The greatest depth anywhere, kept up to date so the bounds never need a scan.
    deepest: f32,
    /// When the last flake landed on it; melting starts `SNOW_IDLE_MELT_DELAY` after that.
    last_landing: f64,
    settle_clock: f32,
    /// The columns changed since the last frame, and the greatest depth any of them reached.
    dirty_from: i32,
    dirty_to: i32,
    dirty_depth: f32,
}

impl Blanket {
    fn new(surface_id: usize, base_y: i32, spans: Vec<(i32, i32)>, now: f64) -> Blanket {
        let left = spans[0].0;
        let end = spans[spans.len() - 1].1;
        Blanket {
            surface_id,
            base_y,
            left,
            depth: vec![0.0; (end - left) as usize],
            spans,
            deepest: 0.0,
            last_landing: now,
            settle_clock: 0.0,
            dirty_from: 0,
            dirty_to: 0,
            dirty_depth: 0.0,
        }
    }

    fn end(&self) -> i32 {
        self.left + self.depth.len() as i32
    }

    /// The index in `depth` of a column, if it lies on a visible part of the edge.
    fn column(&self, col: i32) -> Option<usize> {
        if col < self.left || col >= self.end() || !self.spans.iter().any(|&(l, r)| col >= l && col < r) {
            return None;
        }
        Some((col - self.left) as usize)
    }

    /// The depth shown at a column: what is stored, rounded away over the last columns before
    /// the end of a visible stretch, so the layer ends in a shoulder instead of a cliff.
    fn depth_at(&self, col: i32) -> f32 {
        let Some(i) = self.column(col) else { return 0.0 };
        let raw = self.depth[i];
        if raw <= 0.0 {
            return 0.0;
        }
        let span = self.spans[self.spans.partition_point(|s| s.1 <= col)];
        let to_end = (col - span.0 + 1).min(span.1 - col) as f32;
        let t = (to_end / SNOW_END_ROUNDING).min(1.0);
        raw * t * t * (3.0 - 2.0 * t)
    }

    /// The layer's bounds, a pixel of air around them.
    fn rect(&self) -> RectI {
        RectI::new(self.left - 1, self.base_y - self.deepest.ceil() as i32 - 1, self.end() + 1, self.base_y + 1)
    }

    /// The snow on the edge, in square pixels.
    fn area(&self) -> f32 {
        self.depth.iter().sum()
    }

    /// Remembers that the columns in `[from, to)` changed, having been up to `depth` deep.
    fn touch(&mut self, from: i32, to: i32, depth: f32) {
        if self.dirty_from < self.dirty_to {
            self.dirty_from = self.dirty_from.min(from);
            self.dirty_to = self.dirty_to.max(to);
        } else {
            self.dirty_from = from;
            self.dirty_to = to;
        }
        self.dirty_depth = self.dirty_depth.max(depth);
    }

    fn take_dirty(&mut self) -> Option<RectI> {
        if self.dirty_from >= self.dirty_to {
            return None;
        }
        let rect = RectI::new(self.dirty_from - 1, self.base_y - self.dirty_depth.ceil() as i32 - 1, self.dirty_to + 1, self.base_y + 1);
        self.dirty_from = 0;
        self.dirty_to = 0;
        self.dirty_depth = 0.0;
        Some(rect)
    }

    fn refresh_deepest(&mut self) {
        self.deepest = self.depth.iter().fold(0.0, |m, d| m.max(*d));
    }

    /// Lets the steep parts of the visible layer settle (see `settle_profile`). True if anything
    /// moved.
    fn settle(&mut self) -> bool {
        let mut moved = false;
        for &(l, r) in &self.spans {
            let depth = &mut self.depth[(l - self.left) as usize..(r - self.left) as usize];
            moved |= settle_profile(depth);
        }
        if moved {
            self.refresh_deepest();
        }
        moved
    }

    fn draw(&self, buf: &mut [u32], stride: usize, clip: RectI) {
        fill_snow_layer(buf, stride, clip, self.base_y, self.left..self.end(), |col| self.depth_at(col));
    }
}

/// The shape of one landing: 1 at the centre, 0 with a flat slope at `u` = +/-1.
fn bump(u: f32) -> f32 {
    let v = 1.0 - u * u;
    v * v
}

/// One settling step over a visible stretch of a layer: wherever it is steeper than `SNOW_SLOPE`
/// pixels per column, half the excess moves into the lower neighbour, in a pass each way. The
/// amount of snow is kept; only cliffs and spikes go. Returns whether anything moved.
fn settle_profile(depth: &mut [f32]) -> bool {
    let mut moved = false;
    let mut slide = |higher: &mut f32, lower: &mut f32| {
        let excess = *higher - *lower - SNOW_SLOPE;
        if excess > 0.01 {
            let half = excess * 0.5;
            *higher -= half;
            *lower += half;
            moved = true;
        }
    };
    for i in 0..depth.len().saturating_sub(1) {
        let (a, b) = depth.split_at_mut(i + 1);
        slide(&mut a[i], &mut b[0]);
    }
    for i in (1..depth.len()).rev() {
        let (a, b) = depth.split_at_mut(i);
        slide(&mut b[0], &mut a[i - 1]);
    }
    moved
}

/// What is under the pointer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Hit {
    Blanket(usize),
    Ball(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CursorKind {
    None,
    Snow,
    Snowball,
}

pub struct Engine {
    settings: Settings,
    rng: Rng,
    flakes: Vec<Flake>,
    objects: Vec<Snowball>,
    blankets: Vec<Blanket>,
    surfaces: Vec<Surface>,
    walls: Vec<(f32, f32, f32, f32)>,
    screen_w: f32,
    screen_h: f32,
    wind: f32,
    wind_target: f32,
    wind_timer: f32,
    hovered: Option<Hit>,
    dragged: Option<u32>,
    drag_offset: (f32, f32),
    drag_samples: VecDeque<(f64, f32, f32)>,
    last_move_time: f64,
    last_point: (f32, f32),
    enabled: bool,
    populated: bool,
    next_id: u32,
    dirty: Vec<RectI>,
}

fn object_rect(o: &Snowball) -> RectI {
    // Covers the base ball and the two tiers a snowman carries above it.
    let r = o.radius.max(2.0);
    RectI::around_ellipse(o.x, o.y - r * 0.75, r, r * 1.75)
}

fn flake_rect(f: &Flake) -> RectI {
    RectI::around_ellipse(f.x, f.y, f.radius, f.radius)
}

/// The radius of a ball made from a given amount of snow.
fn radius_for_area(area: f32) -> f32 {
    (RETAINED * area / PI).sqrt()
}

impl Engine {
    pub fn new(settings: Settings, seed: u64) -> Engine {
        Engine {
            settings,
            rng: Rng::new(seed),
            flakes: Vec::new(),
            objects: Vec::new(),
            blankets: Vec::new(),
            surfaces: Vec::new(),
            walls: Vec::new(),
            screen_w: 1920.0,
            screen_h: 1080.0,
            wind: 0.0,
            wind_target: 0.0,
            wind_timer: 0.0,
            hovered: None,
            dragged: None,
            drag_offset: (0.0, 0.0),
            drag_samples: VecDeque::new(),
            last_move_time: 0.0,
            last_point: (0.0, 0.0),
            enabled: true,
            populated: false,
            next_id: 1,
            dirty: Vec::new(),
        }
    }

    pub fn set_settings(&mut self, settings: Settings) {
        self.settings = settings;
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    /// Whether a drag is in progress.
    #[cfg(test)]
    pub fn is_dragging(&self) -> bool {
        self.dragged.is_some()
    }

    /// Anything for the overlay to draw. While false the renderer can idle completely.
    pub fn has_visible_snow(&self) -> bool {
        self.enabled && !(self.flakes.is_empty() && self.objects.is_empty() && self.blankets.is_empty())
    }

    pub fn set_screen(&mut self, width: f32, height: f32) {
        self.screen_w = width.max(1.0);
        self.screen_h = height.max(1.0);
    }

    pub fn toggle(&mut self) -> bool {
        self.enabled = !self.enabled;
        if !self.enabled {
            self.clear_all();
        }
        self.enabled
    }

    pub fn clear_snow(&mut self) {
        for blanket in &self.blankets {
            self.dirty.push(blanket.rect());
        }
        for o in &self.objects {
            self.dirty.push(object_rect(o).union(o.prev_rect));
        }
        self.blankets.clear();
        self.objects.clear();
        self.hovered = None;
        self.dragged = None;
        self.drag_samples.clear();
    }

    pub fn clear_all(&mut self) {
        for f in &self.flakes {
            self.dirty.push(flake_rect(f));
        }
        self.clear_snow();
        self.flakes.clear();
    }

    /// Replaces the landing surfaces. Snowballs on a surface that vanished or moved vertically
    /// drop off, and so does the snow on it, as a burst of flakes. Snow on a stretch of edge
    /// that came to be covered by a window in front simply goes with it.
    pub fn set_surfaces(&mut self, surfaces: Vec<Surface>, now: f64) {
        for i in (0..self.objects.len()).rev() {
            if !self.objects[i].attached {
                continue;
            }
            let (id, x) = (self.objects[i].surface_id, self.objects[i].x);
            let stays = surfaces.iter().any(|n| n.id == id && (n.top - self.surface_top(id)).abs() < 1.5 && n.contains(x));
            if !stays {
                self.detach(i, now);
            }
        }
        for b in (0..self.blankets.len()).rev() {
            let (id, base_y) = (self.blankets[b].surface_id, self.blankets[b].base_y);
            match surfaces.iter().find(|s| s.id == id && (s.top - base_y as f32).abs() < 1.5) {
                None => self.drop_blanket(b),
                Some(s) => {
                    let spans = column_spans(&s.spans);
                    if spans != self.blankets[b].spans {
                        self.re_span(b, spans);
                    }
                }
            }
        }
        self.surfaces = surfaces;
    }

    /// The application windows as (left, top, right, bottom). Snow lands on their top edges; a
    /// flake that the wind drifts into the side of one, below that edge, is stopped there.
    pub fn set_walls(&mut self, walls: Vec<(f32, f32, f32, f32)>) {
        self.walls = walls;
    }

    fn surface_top(&self, id: usize) -> f32 {
        self.surfaces.iter().find(|s| s.id == id).map_or(f32::NAN, |s| s.top)
    }

    /// The edge a snowball rested on is gone or moved: the ball drops.
    fn detach(&mut self, index: usize, now: f64) {
        let rng = &mut self.rng;
        let o = &mut self.objects[index];
        o.attached = false;
        o.vx = (rng.unit() - 0.5) * 40.0;
        o.vy = 20.0;
        o.last_interaction = now;
        o.dirty = true;
    }

    /// The visible part of an edge changed shape: keep the snow that is still on a visible
    /// column; the rest is hidden now.
    fn re_span(&mut self, b: usize, spans: Vec<(i32, i32)>) {
        if spans.is_empty() {
            // A window in front now covers the whole edge. The snow stays where it is, out of
            // sight, for when the edge is uncovered again; it does not fall off in front of
            // that window.
            let blanket = &mut self.blankets[b];
            blanket.touch(blanket.left, blanket.end(), blanket.deepest);
            blanket.spans.clear();
            return;
        }
        let old = &self.blankets[b];
        let (old_left, old_end, deepest) = (old.left, old.end(), old.deepest);
        let new_left = spans[0].0;
        let new_end = spans[spans.len() - 1].1;
        let mut depth = vec![0.0; (new_end - new_left) as usize];
        for (i, d) in old.depth.iter().enumerate() {
            let col = old_left + i as i32;
            if *d > 0.0 && col >= new_left && col < new_end {
                depth[(col - new_left) as usize] = *d;
            }
        }
        let blanket = &mut self.blankets[b];
        blanket.left = new_left;
        blanket.depth = depth;
        blanket.spans = spans;
        blanket.touch(old_left.min(new_left), old_end.max(new_end), deepest);
    }

    /// Takes a layer off its edge, forgetting it on screen.
    fn remove_blanket(&mut self, b: usize) {
        self.dirty.push(self.blankets[b].rect());
        self.blankets.remove(b);
        self.hovered = match self.hovered {
            Some(Hit::Blanket(i)) if i == b => None,
            Some(Hit::Blanket(i)) => Some(Hit::Blanket(i - 1)),
            other => other,
        };
    }

    /// The edge is gone or moved: its snow comes down as a burst of flakes.
    fn drop_blanket(&mut self, b: usize) {
        let (area, base_y, left, end) = {
            let k = &self.blankets[b];
            (k.area(), k.base_y, k.left, k.end())
        };
        self.remove_blanket(b);
        let count = ((area / 150.0) as i32).clamp(2, 40);
        for _ in 0..count {
            if self.flakes.len() >= MAX_FLAKES {
                break;
            }
            let x = self.rng.between(left as f32, end as f32);
            let (drift, fall, radius) = (self.rng.between(-30.0, 30.0), self.rng.between(10.0, 60.0), self.rng.between(1.5, 3.5));
            // Below where the edge was, so that it falls onto whatever is under that, not back
            // onto an edge at the same height.
            let flake = Flake { x, y: base_y as f32 + 2.0, vx: drift, vy: fall, radius, is_burst: true };
            self.flakes.push(flake);
        }
    }

    pub fn update(&mut self, delta_seconds: f64, now: f64) {
        if !self.enabled {
            return;
        }
        let dt = (delta_seconds as f32).clamp(0.001, 0.05);
        self.update_wind(dt);
        self.ensure_flake_count();
        self.update_flakes(dt, now);
        // Nearly sorted already: a flake moves a pixel or two per frame. The order lets
        // `draw_region` skip the flakes outside a region's column.
        self.flakes.sort_by(|a, b| a.x.total_cmp(&b.x));
        self.update_objects(dt, now);
        self.update_blankets(dt, now);
        self.flush_object_dirty();
    }

    fn update_wind(&mut self, dt: f32) {
        self.wind_timer -= dt;
        if self.wind_timer <= 0.0 {
            self.wind_target = if self.settings.wind_enabled {
                (self.rng.unit() * 2.0 - 1.0) * self.settings.wind_strength
            } else {
                0.0
            };
            self.wind_timer = self.rng.between(0.8, 3.3);
        }
        self.wind += (self.wind_target - self.wind) * (dt * 2.0).min(1.0);
    }

    fn ensure_flake_count(&mut self) {
        let target = self.settings.flake_amount.max(0.0) as usize;
        let mut ambient = self.flakes.iter().filter(|f| !f.is_burst).count();
        while ambient > target {
            match self.flakes.iter().rposition(|f| !f.is_burst) {
                Some(i) => {
                    let flake = self.flakes.remove(i);
                    self.dirty.push(flake_rect(&flake));
                    ambient -= 1;
                }
                None => break,
            }
        }

        let to_add = target.saturating_sub(ambient).min(8);
        let mut added = 0;
        for _ in 0..to_add {
            if self.flakes.len() >= MAX_FLAKES {
                break;
            }
            let radius = (self.settings.flake_size * self.rng.between(0.6, 1.4)).max(0.8);
            // Flakes only ever enter from the top edge: nothing pops into view, and nothing falls
            // in front of a window it should have landed on. Until the screen has its first full
            // population they start spread over a screen's height above that edge, as if it had
            // been snowing there all along, so the first ones arrive in a steady stream; later
            // ones start just above it.
            let reach = if self.populated { 20.0 } else { self.screen_h.max(1.0) };
            // Above the highest top edge too, should one lie above the screen: a flake that
            // started below such an edge would fall in front of the window instead of landing.
            let ceiling = self.surfaces.iter().fold(0.0f32, |highest, s| highest.min(s.top));
            let (x, y) = (self.rng.unit() * self.screen_w, ceiling - radius - self.rng.unit() * reach);
            self.flakes.push(Flake {
                x,
                y,
                vx: (self.rng.unit() - 0.5) * 12.0,
                vy: self.settings.fall_speed * self.rng.between(0.7, 1.3),
                radius,
                is_burst: false,
            });
            added += 1;
        }
        if target > 0 && ambient + added >= target {
            self.populated = true;
        }
    }

    fn update_flakes(&mut self, dt: f32, now: f64) {
        let fall_speed = self.settings.fall_speed;
        let wind = self.wind;
        for i in (0..self.flakes.len()).rev() {
            let (old_x, old_edge, old_y, old_rect) = {
                let f = &self.flakes[i];
                (f.x, f.y + f.radius, f.y, flake_rect(f))
            };
            let (mut x, y, radius) = {
                let f = &mut self.flakes[i];
                f.vy = (f.vy + FLAKE_GRAVITY * dt).min(fall_speed * 2.5 + 100.0);
                f.x += (f.vx + wind) * dt;
                f.y += f.vy * dt;
                (f.x, f.y, f.radius)
            };
            // A flake that drifts into the side of a window, under its top edge, would go on
            // falling in front of the window. The side is a wall: it stays outside and slides
            // down along it until the wind lets go. Flakes that started inside a window (a
            // burst from a moved edge) are not touched.
            if self.inside_a_wall(x, y) && !self.inside_a_wall(old_x, old_y) {
                self.flakes[i].x = old_x;
                x = old_x;
            }
            self.dirty.push(old_rect.union(RectI::around_ellipse(x, y, radius, radius)));

            if let Some(surface) = self.find_surface_crossing(x, old_edge, y + radius, old_y, 0.0) {
                self.flakes.remove(i);
                self.add_snow(surface, x, 1.0, now);
                continue;
            }
            if y - radius > self.screen_h + 30.0 || x < -80.0 || x > self.screen_w + 80.0 {
                self.flakes.remove(i);
            }
        }
    }

    /// Whether a point lies within an application window, below its top edge.
    fn inside_a_wall(&self, x: f32, y: f32) -> bool {
        self.walls.iter().any(|&(left, top, right, bottom)| x >= left && x < right && y >= top && y < bottom)
    }

    fn update_objects(&mut self, dt: f32, now: f64) {
        for i in (0..self.objects.len()).rev() {
            if self.objects[i].held {
                continue;
            }

            if !self.objects[i].attached {
                let (x, y, radius, old_edge, old_y) = {
                    let o = &mut self.objects[i];
                    let (old_edge, old_y) = (o.y + o.radius, o.y);
                    o.vy += BALL_GRAVITY * dt;
                    o.y += o.vy * dt;
                    o.x += o.vx * dt;
                    o.dirty = true;
                    (o.x, o.y, o.radius, old_edge, old_y)
                };
                if let Some(s) = self.find_surface_crossing(x, old_edge, y + radius, old_y, SINK) {
                    let (id, rest) = (self.surfaces[s].id, self.resting_y(s, x, radius));
                    let o = &mut self.objects[i];
                    o.attached = true;
                    o.surface_id = id;
                    o.y = rest;
                    o.vx = 0.0;
                    o.vy = 0.0;
                } else if y > self.screen_h + 100.0 {
                    let rect = object_rect(&self.objects[i]).union(self.objects[i].prev_rect);
                    self.dirty.push(rect);
                    self.objects.remove(i);
                }
                continue;
            }

            // A resting ball follows the snow under it as it builds up or melts away.
            let (id, x, radius, y) = {
                let o = &self.objects[i];
                (o.surface_id, o.x, o.radius, o.y)
            };
            let rest = self.surfaces.iter().find(|s| s.id == id).map(|s| self.resting_y_by_top(s.top, x, radius));
            if let Some(rest) = rest {
                if (rest - y).abs() > 0.25 {
                    let o = &mut self.objects[i];
                    o.y = rest;
                    o.dirty = true;
                }
            }

            // Balls that are left alone melt away.
            if now - self.objects[i].last_interaction > BALL_MELT_DELAY {
                self.objects[i].radius -= BALL_MELT_RATE * dt;
                self.objects[i].dirty = true;
                if self.objects[i].radius < 3.0 {
                    let o = self.objects[i];
                    self.dirty.push(object_rect(&o).union(o.prev_rect));
                    self.objects.remove(i);
                    self.spawn_burst(o.x, o.y, o.radius.max(2.0), 4, 0.0, 0.0);
                }
            }
        }
    }

    /// Where a ball of `radius` rests when it lands on surface `s` at `x`: on top of the snow
    /// there, sunk a little way into it.
    fn resting_y(&self, s: usize, x: f32, radius: f32) -> f32 {
        self.resting_y_by_top(self.surfaces[s].top, x, radius)
    }

    fn resting_y_by_top(&self, top: f32, x: f32, radius: f32) -> f32 {
        let snow = self.blankets.iter().find(|b| (b.base_y as f32 - top).abs() < 1.5).map_or(0.0, |b| b.depth_at(x.floor() as i32));
        top - snow * (1.0 - SINK) - radius
    }

    /// A layer in steps a few times a second: steep parts settle, and a layer that has received
    /// nothing for a while melts.
    fn update_blankets(&mut self, dt: f32, now: f64) {
        for b in (0..self.blankets.len()).rev() {
            let melting = now - self.blankets[b].last_landing > SNOW_IDLE_MELT_DELAY;
            self.blankets[b].settle_clock += dt;
            if self.blankets[b].settle_clock < MELT_STEP {
                continue;
            }
            let step = self.blankets[b].settle_clock * SNOW_MELT_RATE;
            self.blankets[b].settle_clock = 0.0;
            let blanket = &mut self.blankets[b];
            let (left, end, deepest) = (blanket.left, blanket.end(), blanket.deepest);
            let slumped = blanket.settle();
            let melted = if melting {
                for d in blanket.depth.iter_mut() {
                    *d = (*d - step).max(0.0);
                }
                blanket.refresh_deepest();
                true
            } else {
                false
            };
            if slumped || melted {
                blanket.touch(left, end, deepest);
            }
            if melted && blanket.deepest < 0.05 {
                // What is left is not worth drawing. Melted snow is gone; it does not fall.
                self.remove_blanket(b);
            }
        }
    }

    /// The surface a falling thing lands on: the topmost one at `x`. It lands when its lower
    /// edge reaches the snow lying there between `old_edge` and `new_edge` — or, if it was let go
    /// already overlapping that snow with its centre still above the edge itself (`old_centre`),
    /// at once: a ball set down on a ledge rests on it instead of dropping through it, however
    /// far it was pressed into the snow. It settles `sink` of the layer's depth into it.
    fn find_surface_crossing(&self, x: f32, old_edge: f32, new_edge: f32, old_centre: f32, sink: f32) -> Option<usize> {
        let mut best: Option<usize> = None;
        let mut best_level = f32::INFINITY;
        for (i, s) in self.surfaces.iter().enumerate() {
            if !s.contains(x) {
                continue;
            }
            let level = s.top - self.snow_depth(s.id, x) * (1.0 - sink);
            let reached = old_edge <= level && new_edge >= level;
            let overlapping = old_edge > level && old_centre <= s.top;
            if !(reached || overlapping) || level >= best_level {
                continue;
            }
            best = Some(i);
            best_level = level;
        }
        best
    }

    fn snow_depth(&self, surface_id: usize, x: f32) -> f32 {
        self.blankets.iter().find(|b| b.surface_id == surface_id).map_or(0.0, |b| b.depth_at(x.floor() as i32))
    }

    /// The layer on a surface, created on first use.
    fn blanket_for(&mut self, surface: usize, now: f64) -> usize {
        let s = &self.surfaces[surface];
        let (id, base_y) = (s.id, s.top.round() as i32);
        if let Some(i) = self.blankets.iter().position(|b| b.surface_id == id && b.base_y == base_y) {
            return i;
        }
        let spans = column_spans(&s.spans);
        self.blankets.push(Blanket::new(id, base_y, spans, now));
        self.blankets.len() - 1
    }

    /// Snow lands on a surface at `x`: a wide, low bump. Where a snowball is resting, it lands
    /// on the ball instead and makes that grow a little.
    fn add_snow(&mut self, surface: usize, x: f32, amount: f32, now: f64) {
        let (id, x) = (self.surfaces[surface].id, self.surfaces[surface].clamp(x));
        let growth = self.settings.snowball_growth_rate;
        let max_radius = self.settings.max_snowball_size;
        let on_ball = self.objects.iter_mut().find(|o| o.attached && o.surface_id == id && (o.x - x).abs() <= (o.radius * 0.8).max(10.0));
        if let Some(o) = on_ball {
            o.radius = (o.radius + growth * amount * 0.15).min(max_radius);
            o.last_interaction = now;
            o.dirty = true;
            return;
        }

        let b = self.blanket_for(surface, now);
        let peak = self.settings.build_up_speed * amount;
        let max_depth = self.settings.max_pile_height;
        let centre = x.round() as i32;
        let blanket = &mut self.blankets[b];
        let mut reached = 0.0f32;
        for dx in -SNOW_SPREAD_I..=SNOW_SPREAD_I {
            let col = centre + dx;
            let bump = peak * bump(dx as f32 / SNOW_SPREAD);
            if let Some(d) = blanket.column(col).map(|i| &mut blanket.depth[i]) {
                *d = (*d + bump).min(max_depth);
                reached = reached.max(*d);
            }
        }
        blanket.last_landing = now;
        blanket.deepest = blanket.deepest.max(reached);
        blanket.touch(centre - SNOW_SPREAD_I, centre + SNOW_SPREAD_I + 1, reached);
    }

    fn trim_objects(&mut self) {
        while self.objects.len() > MAX_OBJECTS {
            match self.objects.iter().position(|o| !o.held) {
                Some(i) => {
                    let rect = object_rect(&self.objects[i]).union(self.objects[i].prev_rect);
                    self.dirty.push(rect);
                    self.objects.remove(i);
                }
                None => break,
            }
        }
    }

    fn spawn_burst(&mut self, x: f32, y: f32, radius: f32, count: i32, base_vx: f32, base_vy: f32) {
        for _ in 0..count {
            if self.flakes.len() >= MAX_FLAKES {
                break;
            }
            let r = (radius * self.rng.between(0.15, 0.40)).clamp(1.0, FLAKE_REACH - 4.0);
            self.flakes.push(Flake {
                x: x + (self.rng.unit() - 0.5) * radius * 2.0,
                y: y + (self.rng.unit() - 0.5) * radius * 2.0,
                vx: base_vx + (self.rng.unit() - 0.5) * 100.0,
                vy: base_vy + self.rng.unit() * 80.0,
                radius: r,
                is_burst: true,
            });
        }
    }

    /// Lays snow along every edge at once.
    pub fn fill_now(&mut self, now: f64) {
        for si in 0..self.surfaces.len() {
            let spans = self.surfaces[si].spans.clone();
            for (left, right) in spans {
                let count = (((right - left) / 24.0) as i32).clamp(1, 120);
                for i in 0..count {
                    let x = left + (i as f32 + self.rng.unit()) * (right - left) / count as f32;
                    self.add_snow(si, x, 2.5, now);
                }
            }
        }
    }

    // ------------------------------------------------------------ pointer

    /// Called every frame with the pointer position, also while the overlay is click-through.
    pub fn pointer(&mut self, p: (f32, f32), _now: f64) -> CursorKind {
        self.hovered = self.find_hit(p);
        self.cursor_kind()
    }

    pub fn wants_mouse(&self) -> bool {
        self.dragged.is_some() || self.hovered.is_some()
    }

    /// Whether settled snow or a snowball sits under a screen point, for per-point hit testing.
    pub fn hits(&self, p: (f32, f32)) -> bool {
        self.dragged.is_some() || self.find_hit(p).is_some()
    }

    pub fn cursor_kind(&self) -> CursorKind {
        match self.dragged.map(Hit::Ball).or(self.hovered) {
            Some(Hit::Ball(id)) if self.index_of(id).is_some() => CursorKind::Snowball,
            Some(Hit::Blanket(b)) if b < self.blankets.len() => CursorKind::Snow,
            _ => CursorKind::None,
        }
    }

    pub fn mouse_down(&mut self, p: (f32, f32), now: f64) -> bool {
        let hit = self.find_hit(p);
        let id = match hit {
            Some(Hit::Ball(id)) => id,
            // Picking snow up gathers it into a snowball.
            Some(Hit::Blanket(b)) => match self.ball_from_snow(b, p, now) {
                Some(id) => id,
                None => return false,
            },
            None => return false,
        };
        let Some(i) = self.index_of(id) else { return false };
        self.hovered = Some(Hit::Ball(id));
        self.drag_offset = match hit {
            Some(Hit::Blanket(_)) => (0.0, 0.0),
            _ => (self.objects[i].x - p.0, self.objects[i].y - p.1),
        };

        let (ox, oy) = self.drag_offset;
        let o = &mut self.objects[i];
        o.attached = false;
        o.held = true;
        o.x = p.0 + ox;
        o.y = p.1 + oy;
        o.vx = 0.0;
        o.vy = 0.0;
        o.last_interaction = now;
        o.dirty = true;

        self.dragged = Some(id);
        self.drag_samples.clear();
        self.drag_samples.push_back((now, p.0, p.1));
        self.last_point = p;
        self.last_move_time = now;
        true
    }

    /// Scoops up the snow around a point and makes a held snowball of it.
    fn ball_from_snow(&mut self, b: usize, p: (f32, f32), now: f64) -> Option<u32> {
        let area = self.scoop_all(b, p.0, SCOOP_HALF_WIDTH);
        if area <= 0.0 {
            return None;
        }
        let (id, surface_id) = (self.next_id, self.blankets[b].surface_id);
        self.next_id += 1;
        self.objects.push(Snowball {
            id,
            surface_id,
            attached: false,
            held: true,
            x: p.0,
            y: p.1,
            radius: radius_for_area(area).max(4.0),
            vx: 0.0,
            vy: 0.0,
            stack_level: 0,
            last_interaction: now,
            dirty: true,
            prev_rect: RectI::default(),
        });
        self.trim_objects();
        Some(id)
    }

    pub fn mouse_move(&mut self, p: (f32, f32), now: f64) {
        let Some(id) = self.dragged else {
            self.hovered = self.find_hit(p);
            return;
        };
        let Some(i) = self.index_of(id) else { return };
        let (ox, oy, radius, max_radius, growth) =
            (self.drag_offset.0, self.drag_offset.1, self.objects[i].radius, self.settings.max_snowball_size, self.settings.snowball_growth_rate);
        let (bx, by) = (p.0 + ox, p.1 + oy);
        {
            let o = &mut self.objects[i];
            o.x = bx;
            o.y = by;
            o.held = true;
            o.last_interaction = now;
            o.dirty = true;
        }

        // Rolling over settled snow carries it over to the ball. What a column gives up depends
        // on how much of the way lay over it, not on how many mouse events the way came in.
        if p.0 != self.last_point.0 {
            if let Some(b) = self.blanket_under_ball(bx, by, radius) {
                let half_width = (radius * 0.9).max(SCOOP_HALF_WIDTH);
                let area = self.scoop_path(b, self.last_point.0 + ox, bx, half_width, growth);
                let o = &mut self.objects[i];
                o.radius = (o.radius * o.radius + RETAINED * area / PI).sqrt().min(max_radius);
            }
        }

        self.drag_samples.push_back((now, p.0, p.1));
        while self.drag_samples.len() > 2 && now - self.drag_samples.front().unwrap().0 > DRAG_VELOCITY_WINDOW {
            self.drag_samples.pop_front();
        }
        self.last_point = p;
        self.last_move_time = now;
    }

    /// Takes all the snow around `x` on a layer, within `half_width`: everything under the
    /// centre, smoothly nothing at the rim.
    fn scoop_all(&mut self, b: usize, x: f32, half_width: f32) -> f32 {
        let (from, to) = ((x - half_width).floor() as i32, (x + half_width).ceil() as i32);
        self.take_from(b, from, to, |col, lying| {
            let u = (col as f32 + 0.5 - x) / half_width;
            if u.abs() < 1.0 { lying * (1.0 - u * u) } else { 0.0 }
        })
    }

    /// The snow a ball picks up rolling along a layer from `from` to `to` (ball centres, x only),
    /// its scoop reaching `half_width` either side. A column gives up a share of what lies on it
    /// that grows with the part of the way within `half_width` of it, weighted `1 - u^2` by the
    /// offset `u`: so a ball that passes a column from rim to rim takes `ROLL_TAKEN` of it (at
    /// the default growth rate) in that one pass, however the way was split into mouse events.
    fn scoop_path(&mut self, b: usize, from: f32, to: f32, half_width: f32, growth: f32) -> f32 {
        let (start, end) = (from.min(to), from.max(to));
        let (first, last) = ((start - half_width).floor() as i32, (end + half_width).ceil() as i32);
        // A full pass keeps a column under the ball for the integral of 1 - u^2 over -1..1, in
        // units of half_width: 4/3.
        let rate = growth * -(1.0 - ROLL_TAKEN).ln() / (4.0 / 3.0);
        let integral = |u: f32| u - u * u * u / 3.0;
        self.take_from(b, first, last, |col, lying| {
            let centre = col as f32 + 0.5;
            let (low, high) = (((start - centre) / half_width).max(-1.0), ((end - centre) / half_width).min(1.0));
            if low >= high {
                return 0.0;
            }
            let under = integral(high) - integral(low);
            lying * (1.0 - (-rate * under).exp())
        })
    }

    /// Takes snow out of the columns `from..=to` of a layer: at each, what `take` says for the
    /// column and the depth lying there. Returns what was taken, in square pixels.
    fn take_from(&mut self, b: usize, from: i32, to: i32, take: impl Fn(i32, f32) -> f32) -> f32 {
        let blanket = &mut self.blankets[b];
        let (mut taken, mut deepest) = (0.0f32, 0.0f32);
        for col in from..=to {
            let Some(d) = blanket.column(col).map(|i| &mut blanket.depth[i]) else { continue };
            let lying = *d;
            if lying <= 0.0 {
                continue;
            }
            let amount = take(col, lying).clamp(0.0, lying);
            if amount <= 0.0 {
                continue;
            }
            *d = lying - amount;
            taken += amount;
            deepest = deepest.max(lying);
        }
        blanket.refresh_deepest();
        blanket.touch(from, to + 1, deepest);
        taken
    }

    pub fn mouse_up(&mut self, p: (f32, f32), now: f64) -> bool {
        let Some(id) = self.dragged else { return false };
        self.dragged = None;
        let Some(i) = self.index_of(id) else { return true };
        self.objects[i].held = false;

        let (vx, vy) = self.release_velocity(now);
        if (vx * vx + vy * vy).sqrt() > BREAK_SPEED {
            self.break_snowball(i, vx, vy);
        } else {
            self.drop_snowball(i, vx, vy, now);
        }

        self.drag_samples.clear();
        self.hovered = self.find_hit(p);
        self.flush_object_dirty();
        true
    }

    /// Mouse capture was lost mid-drag: drop the ball where it is, without a throw.
    pub fn capture_lost(&mut self, now: f64) {
        let Some(id) = self.dragged else { return };
        self.dragged = None;
        self.drag_samples.clear();
        if let Some(i) = self.index_of(id) {
            self.objects[i].held = false;
            self.drop_snowball(i, 0.0, 0.0, now);
        }
        self.flush_object_dirty();
    }

    /// Velocity over the last `DRAG_VELOCITY_WINDOW` of pointer motion. Raw per-event velocity
    /// is unusable (a 1000 Hz mouse reports thousands of px/s during a normal drag), and a
    /// pointer that stopped before the release must not throw at all.
    fn release_velocity(&self, now: f64) -> (f32, f32) {
        if now - self.last_move_time > STATIONARY_RELEASE_DELAY || self.drag_samples.len() < 2 {
            return (0.0, 0.0);
        }
        let (t0, x0, y0) = *self.drag_samples.front().unwrap();
        let (t1, x1, y1) = *self.drag_samples.back().unwrap();
        let seconds = t1 - t0;
        if seconds < 0.016 {
            return (0.0, 0.0);
        }
        (((x1 - x0) as f64 / seconds) as f32, ((y1 - y0) as f64 / seconds) as f32)
    }

    fn find_stack_target(&self, item: u32) -> Option<u32> {
        let me = self.index_of(item)?;
        let (ix, iy, ir) = (self.objects[me].x, self.objects[me].y, self.objects[me].radius);
        self.objects
            .iter()
            .filter(|o| o.id != item && !o.held && o.stack_level < 2)
            .find(|o| {
                let reach = o.radius + ir + 12.0;
                let (dx, dy) = (o.x - ix, o.y - iy);
                dx * dx + dy * dy <= reach * reach
            })
            .map(|o| o.id)
    }

    fn drop_snowball(&mut self, i: usize, vx: f32, vy: f32, now: f64) {
        self.objects[i].last_interaction = now;
        let item = self.objects[i];
        if let Some(target) = self.find_stack_target(item.id) {
            // Dropped onto another snowball: the two become a taller snowman.
            let t = self.index_of(target).unwrap();
            self.objects[t].stack_level = (self.objects[t].stack_level + 1).min(2);
            self.objects[t].radius = self.objects[t].radius.max(item.radius * 0.85);
            self.objects[t].last_interaction = now;
            self.objects[t].dirty = true;
            self.dirty.push(object_rect(&item).union(item.prev_rect));
            self.objects.remove(i);
            return;
        }

        let o = &mut self.objects[i];
        o.attached = false;
        o.vx = (vx * 0.15).clamp(-250.0, 250.0);
        o.vy = (vy * 0.15).clamp(-250.0, 250.0);
        o.dirty = true;
    }

    fn break_snowball(&mut self, i: usize, vx: f32, vy: f32) {
        let o = self.objects[i];
        self.dirty.push(object_rect(&o).union(o.prev_rect));
        self.objects.remove(i);
        self.spawn_burst(o.x, o.y, o.radius, 12, vx * 0.15, vy * 0.15);
    }

    fn index_of(&self, id: u32) -> Option<usize> {
        self.objects.iter().position(|o| o.id == id)
    }

    fn hits_circle(p: (f32, f32), x: f32, y: f32, reach: f32) -> bool {
        let (dx, dy) = (p.0 - x, p.1 - y);
        dx * dx + dy * dy <= reach * reach
    }

    fn find_hit(&self, p: (f32, f32)) -> Option<Hit> {
        for o in self.objects.iter().rev() {
            // The tiers a snowman carries above its base ball are hit targets too.
            let r = o.radius.max(2.0);
            if Self::hits_circle(p, o.x, o.y, r + HIT_PADDING)
                || (o.stack_level >= 1 && Self::hits_circle(p, o.x, o.y - r * 1.2, r * 0.62 + HIT_PADDING))
                || (o.stack_level >= 2 && Self::hits_circle(p, o.x, o.y - r * 2.05, r * 0.42 + HIT_PADDING))
            {
                return Some(Hit::Ball(o.id));
            }
        }
        self.blanket_at(p).map(Hit::Blanket)
    }

    /// The layer of snow under a point: within a few pixels of it where it is thin.
    fn blanket_at(&self, p: (f32, f32)) -> Option<usize> {
        self.blankets.iter().position(|b| {
            let depth = b.depth_at(p.0.floor() as i32);
            depth > 0.25 && p.1 <= (b.base_y + HIT_PADDING as i32) as f32 && p.1 >= b.base_y as f32 - depth - HIT_PADDING
        })
    }

    /// The layer a ball of radius `r` centred at (`x`, `y`) is touching, if any.
    fn blanket_under_ball(&self, x: f32, y: f32, r: f32) -> Option<usize> {
        self.blankets.iter().position(|b| {
            let edge = b.base_y as f32;
            b.depth_at(x.floor() as i32) > 0.25 && y + r >= edge - HIT_PADDING && y - r <= edge + 2.0
        })
    }

    // ------------------------------------------------------------ rendering

    fn flush_object_dirty(&mut self) {
        for o in self.objects.iter_mut() {
            if !o.dirty {
                continue;
            }
            let rect = object_rect(o);
            self.dirty.push(o.prev_rect.union(rect));
            o.prev_rect = rect;
            o.dirty = false;
        }
    }

    /// The regions changed since the last call, merged into update rectangles.
    pub fn take_dirty_rects(&mut self) -> Vec<RectI> {
        self.flush_object_dirty();
        for blanket in &mut self.blankets {
            if let Some(rect) = blanket.take_dirty() {
                self.dirty.push(rect);
            }
        }
        merge_rects(std::mem::take(&mut self.dirty), 2)
    }

    /// Draws every sprite that intersects `region` into the buffer (only `region` is written).
    pub fn draw_region(&self, buf: &mut [u32], stride: usize, region: RectI) {
        // The flakes are kept in x order (see `update`), so a region only has to look at the
        // column it is in: the rest is a scan of the few layers and balls.
        let first = self.flakes.partition_point(|f| f.x < region.left as f32 - FLAKE_REACH);
        for f in &self.flakes[first..] {
            if f.x - FLAKE_REACH > region.right as f32 {
                break;
            }
            if flake_rect(f).intersects(region) {
                let r = f.radius.max(0.5);
                fill_ellipse(buf, stride, region, f.x, f.y, r, r, WHITE);
            }
        }
        for blanket in &self.blankets {
            let crest = blanket.base_y - blanket.deepest.ceil() as i32 - 1;
            if region.bottom > crest && region.top <= blanket.base_y && region.right > blanket.left && region.left < blanket.end() {
                blanket.draw(buf, stride, region);
            }
        }
        for o in &self.objects {
            if object_rect(o).intersects(region) {
                draw_snowball(buf, stride, region, o);
            }
        }
    }
}

fn draw_face(buf: &mut [u32], stride: usize, clip: RectI, x: f32, y: f32, radius: f32) {
    let eye = (radius * 0.1).max(1.0);
    fill_ellipse(buf, stride, clip, x - radius * 0.28, y - radius * 0.18, eye, eye, DARK_SLATE_GRAY);
    fill_ellipse(buf, stride, clip, x + radius * 0.28, y - radius * 0.18, eye, eye, DARK_SLATE_GRAY);
    fill_ellipse(buf, stride, clip, x + radius * 0.42, y + radius * 0.05, radius * 0.34, (radius * 0.11).max(1.0), DARK_ORANGE);
}

fn draw_snowball(buf: &mut [u32], stride: usize, clip: RectI, o: &Snowball) {
    let r = o.radius.max(2.0);
    fill_ellipse(buf, stride, clip, o.x, o.y, r, r, WHITE);
    fill_ellipse(buf, stride, clip, o.x - r * 0.25, o.y - r * 0.3, r * 0.42, r * 0.25, LIGHT_GRAY);

    if o.stack_level >= 1 {
        let (upper_r, upper_y) = (r * 0.62, o.y - r * 1.2);
        fill_ellipse(buf, stride, clip, o.x, upper_y, upper_r, upper_r, WHITE);
        draw_face(buf, stride, clip, o.x, upper_y, upper_r);

        let button = (r * 0.09).max(1.0);
        fill_ellipse(buf, stride, clip, o.x, o.y + r * 0.25, button, button, DARK_SLATE_GRAY);
        fill_ellipse(buf, stride, clip, o.x, o.y + r * 0.55, button, button, DARK_SLATE_GRAY);
    }

    if o.stack_level >= 2 {
        let (top_r, top_y) = (r * 0.42, o.y - r * 2.05);
        fill_ellipse(buf, stride, clip, o.x, top_y, top_r, top_r, WHITE);
        draw_face(buf, stride, clip, o.x, top_y, top_r);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::raster::BACKGROUND;

    const WIN: usize = 7;
    const TOP: f32 = 300.0;
    const GROUND: f32 = 560.0;

    /// An engine with a ground and no falling snow, so that tests about settled snow and balls
    /// are not joined by flakes landing.
    fn engine_with_ground() -> Engine {
        let mut settings = Settings::default();
        settings.flake_amount = 0.0;
        let mut e = Engine::new(settings, 42);
        e.set_screen(1000.0, 600.0);
        e.set_surfaces(vec![Surface { id: GROUND_ID, top: GROUND, spans: vec![(0.0, 1000.0)] }], 0.0);
        e
    }

    /// The depth of the snow on the ground at a column (nothing there yet: 0).
    fn depth(e: &Engine, x: i32) -> f32 {
        e.blankets.first().map_or(0.0, |b| b.depth_at(x))
    }

    /// Snow lands at `x`.
    fn snow_at(e: &mut Engine, x: f32, amount: f32) {
        e.add_snow(0, x, amount, 0.0);
    }

    /// Enough landings at `x` to make the snow there about `target` pixels deep.
    fn snow_deep(e: &mut Engine, x: f32, target: f32) {
        for _ in 0..200 {
            if depth(e, x as i32) >= target {
                return;
            }
            snow_at(e, x, 1.0);
        }
        panic!("the snow at {x} never reached {target}");
    }

    fn held_ball(e: &Engine) -> Snowball {
        *e.objects.iter().find(|o| o.held).expect("a held ball")
    }

    #[test]
    fn flake_lands_on_the_topmost_surface_at_its_x() {
        let mut e = Engine::new(Settings::default(), 1);
        e.set_surfaces(
            vec![
                Surface { id: WIN, top: TOP, spans: vec![(0.0, 500.0)] },
                Surface { id: GROUND_ID, top: GROUND, spans: vec![(0.0, 1000.0)] },
            ],
            0.0,
        );
        assert_eq!(e.find_surface_crossing(300.0, 290.0, 310.0, 300.0, 0.0), Some(0)); // window edge
        assert_eq!(e.find_surface_crossing(700.0, 290.0, 310.0, 300.0, 0.0), None); // nothing crossed over there
        assert_eq!(e.find_surface_crossing(700.0, 550.0, 570.0, 560.0, 0.0), Some(1)); // the ground
    }

    #[test]
    fn a_ball_set_down_on_an_edge_rests_on_it_instead_of_dropping_through() {
        let mut e = engine_with_ground();
        snow_deep(&mut e, 300.0, 8.0);
        // Released with its centre 4 px above the edge: it already overlaps the layer.
        ball_at(&mut e, 300.0, 556.0, 0.0);
        for _ in 0..10 {
            e.update(1.0 / 60.0, 0.6);
        }
        let ball = only_ball(&e);
        assert!(ball.attached, "rests on the snow");
        assert!((ball.y + ball.radius - (GROUND - depth(&e, 300) * 0.7)).abs() < 0.6, "on top of the layer: {}", ball.y);

        // A ball whose centre is below the level of the edge is inside the window: it falls.
        e.mouse_down((300.0, ball.y), 1.0);
        e.mouse_move((300.0, 564.0), 1.02);
        e.mouse_up((300.0, 564.0), 1.5);
        for _ in 0..120 {
            e.update(1.0 / 60.0, 2.0);
        }
        assert!(e.objects.is_empty(), "dropped off the screen");

        // Rolled along and let go with its centre pressed into deep snow, between the crest
        // and the edge: it rests on the snow all the same.
        let mut e = engine_with_ground();
        snow_deep(&mut e, 700.0, 6.0);
        snow_deep(&mut e, 300.0, 12.0);
        assert!(e.mouse_down((700.0, 556.0), 0.0));
        e.mouse_move((300.0, 557.0), 0.5);
        e.mouse_up((300.0, 557.0), 1.0);
        for _ in 0..10 {
            e.update(1.0 / 60.0, 1.1);
        }
        let ball = only_ball(&e);
        assert!(ball.attached, "rests on the snow it was pressed into: y={}", ball.y);
        assert!((ball.y + ball.radius - (GROUND - depth(&e, 300) * 0.7)).abs() < 0.6, "on top of the layer: {}", ball.y);
    }

    #[test]
    fn a_landing_spreads_along_the_edge_and_landings_add_up() {
        let mut e = engine_with_ground();
        e.add_snow(0, 400.0, 1.0, 1.0);
        assert!(e.objects.is_empty(), "settled snow is not an object");
        assert_eq!(e.blankets.len(), 1);
        assert_eq!(e.blankets[0].base_y, 560);
        assert!((depth(&e, 400) - 1.2).abs() < 1e-4, "one landing: the build-up speed, deep at the centre");
        let beside = depth(&e, 420);
        assert!(beside > 0.7 && beside < 0.8, "it spreads sideways with a soft hump: {beside}");
        assert_eq!(depth(&e, 445), 0.0, "but only so far");
        assert_eq!(depth(&e, 400 + 60), 0.0);

        e.add_snow(0, 405.0, 1.0, 1.1);
        assert!(depth(&e, 400) > 1.2, "the second landing adds to the first");
        assert_eq!(e.blankets[0].last_landing, 1.1);
        // Snow does not leave the visible edge.
        e.add_snow(0, 2.0, 3.0, 1.2);
        assert_eq!(depth(&e, -1), 0.0);
    }

    #[test]
    fn neighbouring_landings_merge_into_one_layer() {
        let mut e = engine_with_ground();
        for i in 0..=8 {
            snow_at(&mut e, 200.0 + i as f32 * 12.0, 1.0);
        }
        // Continuous from end to end: no gaps, no separate heaps.
        for x in 200..=296 {
            assert!(depth(&e, x) > 2.5, "snow all along x = {x}: {}", depth(&e, x));
        }
        for x in 222..=274 {
            assert!(depth(&e, x) > 4.0, "a solid body between the outermost landings, x = {x}: {}", depth(&e, x));
        }
        assert!(depth(&e, 248) > depth(&e, 202), "deepest where the landings are densest");
        assert_eq!(depth(&e, 150), 0.0);
        assert_eq!(depth(&e, 345), 0.0);
        // And nothing rings: every column between the crest and the edge is solid.
        let mut buf = vec![BACKGROUND; 1000 * 600];
        e.draw_region(&mut buf, 1000, RectI::new(190, 500, 310, 560));
        for x in 220..280 {
            let top = (560.0 - depth(&e, x)) as usize;
            for y in top + 1..560 {
                assert_eq!(buf[y * 1000 + x as usize] >> 24, 255, "solid at ({x}, {y})");
            }
        }
    }

    #[test]
    fn the_layer_rounds_off_at_the_end_of_a_visible_stretch() {
        let mut e = engine_with_ground();
        for i in 0..10 {
            snow_at(&mut e, 0.0 + i as f32 * 8.0, 1.0); // deep from the very start of the edge to about x = 130
        }
        let full = depth(&e, 40);
        assert!(full > 5.0, "a body of snow: {full}");
        assert!(depth(&e, 1) < full * 0.2, "almost nothing in the first column: {}", depth(&e, 1));
        assert!(depth(&e, 4) < depth(&e, 7) && depth(&e, 7) < full, "rising smoothly towards the body");
        assert!((depth(&e, 30) - full).abs() < 0.5, "the body is not affected: {}", depth(&e, 30));
    }

    #[test]
    fn snow_on_a_part_that_got_covered_is_dropped() {
        let mut e = engine_with_ground();
        e.set_surfaces(vec![Surface { id: WIN, top: TOP, spans: vec![(0.0, 1000.0)] }], 0.0);
        e.add_snow(0, 200.0, 10.0, 0.0);
        e.add_snow(0, 800.0, 10.0, 0.0);
        let kept = depth(&e, 800);

        // A window comes to the front and covers the left half of that edge.
        e.set_surfaces(vec![Surface { id: WIN, top: TOP, spans: vec![(500.0, 1000.0)] }], 0.5);
        assert_eq!(depth(&e, 200), 0.0, "hidden with the part it lay on");
        assert!((depth(&e, 800) - kept).abs() < 1e-4, "the rest stays as it was");
        assert_eq!(e.blankets[0].left, 500);

        // The window moves down: everything on it falls off.
        let before = e.flakes.len();
        e.set_surfaces(vec![Surface { id: WIN, top: TOP + 20.0, spans: vec![(500.0, 1000.0)] }], 1.0);
        assert!(e.blankets.is_empty());
        assert!(e.flakes.len() > before, "as a burst of flakes");
        assert_eq!(e.surfaces[0].top, TOP + 20.0);
    }

    #[test]
    fn an_edge_that_comes_to_be_wholly_covered_keeps_its_snow_out_of_sight() {
        let mut e = engine_with_ground();
        e.set_surfaces(vec![Surface { id: WIN, top: TOP, spans: vec![(0.0, 1000.0)] }], 0.0);
        e.add_snow(0, 200.0, 10.0, 0.0);
        let kept = depth(&e, 200);

        // A window in front comes to cover the whole edge: nothing falls off in front of it,
        // and nothing more lands on it.
        let before = e.flakes.len();
        e.set_surfaces(vec![Surface { id: WIN, top: TOP, spans: vec![] }], 0.5);
        assert_eq!(e.flakes.len(), before, "no burst in front of the window that covers it");
        assert_eq!(e.blankets.len(), 1, "the snow is still there");
        assert_eq!(depth(&e, 200), 0.0, "only out of sight");
        assert!(!e.surfaces[0].contains(200.0));

        // Uncovered again, it is back as it was.
        e.set_surfaces(vec![Surface { id: WIN, top: TOP, spans: vec![(0.0, 1000.0)] }], 1.0);
        assert!((depth(&e, 200) - kept).abs() < 1e-4, "uncovered again: {} from {kept}", depth(&e, 200));
    }

    #[test]
    fn picking_snow_up_makes_a_ball_and_leaves_a_gap() {
        let mut e = engine_with_ground();
        snow_deep(&mut e, 300.0, 6.0);
        assert!(e.mouse_down((300.0, 556.0), 0.0));
        assert!(e.is_dragging());
        let ball = held_ball(&e);
        assert!(ball.radius >= 4.0 && ball.radius <= 9.0, "a ball from the snow taken: {}", ball.radius);
        assert!(!ball.attached);
        assert!(depth(&e, 300) < 1.0, "scooped out where the ball was made: {}", depth(&e, 300));
        assert!((depth(&e, 340) - depth(&e, 260)).abs() < 0.01, "untouched further away");
    }

    #[test]
    fn snow_scooped_out_of_a_deep_layer_settles_back_to_its_angle_of_repose() {
        let mut e = engine_with_ground();
        for x in (200..=400).step_by(6) {
            snow_deep(&mut e, x as f32, 24.0);
        }
        let mut t = 0.0;
        // Left alone, a layer that came from landings does not move.
        let crest = depth(&e, 300);
        for _ in 0..120 {
            t += 1.0 / 60.0;
            e.update(1.0 / 60.0, t);
        }
        assert_eq!(depth(&e, 300), crest);
        let steepest = |e: &Engine| (250..350).map(|c| (depth(e, c) - depth(e, c - 1)).abs()).fold(0.0f32, f32::max);

        // Scoop a hole out of it, leaving walls it would never keep...
        e.scoop_all(0, 300.0, SCOOP_HALF_WIDTH);
        assert!(depth(&e, 300) < 0.5);
        let area = e.blankets[0].area();
        let walls = steepest(&e);
        assert!(walls > 3.0, "the scoop left steep walls: {walls}");

        // ...and in time they slide into it, until it lies at about the angle snow keeps.
        for _ in 0..600 {
            t += 1.0 / 60.0;
            e.update(1.0 / 60.0, t);
        }
        let settled = steepest(&e);
        assert!(settled < walls * 0.5 && settled < SNOW_SLOPE * 2.0, "the walls slid in: {settled} from {walls}");
        assert!(depth(&e, 300) > 2.0, "the hole has filled in from its walls: {}", depth(&e, 300));
        assert!((e.blankets[0].area() - area).abs() < 0.01, "settling moves snow; it does not remove it");
    }

    #[test]
    fn rolling_a_ball_through_snow_grows_it_and_leaves_a_trough() {
        let mut e = engine_with_ground();
        snow_deep(&mut e, 300.0, 8.0);
        snow_deep(&mut e, 100.0, 3.0);
        let before = depth(&e, 300);
        let ahead = depth(&e, 340);

        assert!(e.mouse_down((100.0, 557.0), 0.0));
        let started = held_ball(&e).radius;
        let mut t = 0.0;
        for step in 1..=20 {
            t += 0.016;
            e.mouse_move((100.0 + step as f32 * 10.0, 557.0), t);
        }
        let ball = held_ball(&e);
        assert!(ball.radius > started + 3.0, "the ball grew by what lay in its path: {} from {started}", ball.radius);
        assert!(depth(&e, 250) < before * 0.3, "leaving a nearly bare trough behind it: {} from {before}", depth(&e, 250));
        // It stops where it stops: the snow still under it has had half a pass, no more, and
        // what lies beyond its rim none at all.
        assert!(depth(&e, 300) < before * 0.5 && depth(&e, 300) > 1.0, "half a pass under it at the end: {}", depth(&e, 300));
        assert_eq!(depth(&e, 340), ahead, "in front of it");
        assert_eq!(depth(&e, 420), 0.0, "and taking nothing from where it did not roll");
    }

    #[test]
    fn a_long_roll_through_continuous_snow_makes_a_big_ball() {
        let mut e = engine_with_ground();
        for i in 0..60 {
            snow_at(&mut e, 60.0 + i as f32 * 6.0, 1.0); // about 8 px of snow from x = 60 to 420
        }
        assert!(e.mouse_down((100.0, 557.0), 0.0));
        let mut t = 0.0;
        for step in 1..=30 {
            t += 0.016;
            e.mouse_move((100.0 + step as f32 * 10.0, 557.0), t);
        }
        let ball = held_ball(&e);
        assert!(ball.radius > 16.0, "300 px of rolling through 8 px of snow: {}", ball.radius);
        assert!(ball.radius <= e.settings.max_snowball_size);
        // The path behind it is cleared to a tenth or so of what lay there.
        assert!(depth(&e, 150) < 1.2 && depth(&e, 250) < 1.2, "picked up along the way: {} {}", depth(&e, 150), depth(&e, 250));
    }

    #[test]
    fn how_much_a_rolling_ball_takes_does_not_depend_on_mouse_event_spacing() {
        let roll = |step: f32| {
            let mut e = engine_with_ground();
            for i in 0..60 {
                snow_at(&mut e, 60.0 + i as f32 * 6.0, 1.0);
            }
            assert!(e.mouse_down((100.0, 557.0), 0.0));
            let mut x = 100.0;
            let mut t = 0.0;
            while x < 300.0 {
                t += 0.01;
                x = (x + step).min(300.0);
                e.mouse_move((x, 557.0), t);
            }
            (held_ball(&e).radius, depth(&e, 200))
        };
        let (slow_r, slow_left) = roll(1.0); // 200 events
        let (fast_r, fast_left) = roll(40.0); // 5 events
        let (r, left) = roll(7.0);
        assert!((slow_r - r).abs() < r * 0.12, "1 px steps: {slow_r} vs 7 px steps: {r}");
        assert!((fast_r - r).abs() < r * 0.25, "40 px jumps: {fast_r} vs 7 px steps: {r}");
        assert!((slow_left - left).abs() < 0.4 && (fast_left - left).abs() < 0.4, "{slow_left} {fast_left} vs {left}");
    }

    #[test]
    fn a_ball_far_from_the_edge_takes_nothing() {
        let mut e = engine_with_ground();
        snow_deep(&mut e, 300.0, 6.0);
        snow_deep(&mut e, 100.0, 3.0);
        let before = depth(&e, 300);
        assert!(e.mouse_down((100.0, 557.0), 0.0));
        let started = held_ball(&e).radius;
        e.mouse_move((300.0, 400.0), 0.5); // high above the edge
        assert_eq!(held_ball(&e).radius, started);
        assert_eq!(depth(&e, 300), before);
    }

    /// Turns the snow at `x` into a ball and releases it right there (no throw).
    fn ball_at(e: &mut Engine, x: f32, y: f32, now: f64) {
        assert!(e.mouse_down((x, y), now));
        e.mouse_move((x, y), now + 0.01);
        assert!(e.mouse_up((x, y), now + 0.5)); // stationary before the release: velocity zero
    }

    fn only_ball(e: &Engine) -> Snowball {
        assert_eq!(e.objects.len(), 1, "expected exactly one ball");
        e.objects[0]
    }

    #[test]
    fn stationary_release_does_not_throw() {
        let mut e = engine_with_ground();
        snow_deep(&mut e, 300.0, 6.0);
        ball_at(&mut e, 300.0, 556.0, 0.0);
        let o = only_ball(&e);
        assert!(!o.attached);
        assert_eq!((o.vx, o.vy), (0.0, 0.0));
    }

    #[test]
    fn fast_release_breaks_the_ball_into_a_burst() {
        let mut e = engine_with_ground();
        snow_deep(&mut e, 300.0, 8.0);
        assert!(e.mouse_down((300.0, 556.0), 0.0));
        let mut t = 0.0;
        for step in 1..=10 {
            t += 0.01;
            e.mouse_move((300.0 + step as f32 * 15.0, 556.0), t); // 1500 px/s
        }
        assert!(e.mouse_up((450.0, 556.0), t + 0.01));
        assert!(e.objects.is_empty());
        assert!(e.flakes.iter().filter(|f| f.is_burst).count() >= 10);
    }

    #[test]
    fn dropping_a_ball_onto_another_builds_a_snowman() {
        let mut e = engine_with_ground();
        snow_deep(&mut e, 300.0, 8.0);
        snow_deep(&mut e, 600.0, 8.0);
        ball_at(&mut e, 300.0, 556.0, 0.0);
        ball_at(&mut e, 600.0, 556.0, 10.0);
        assert_eq!(e.objects.len(), 2);

        // Pick the second ball up and put it down next to the first.
        assert!(e.mouse_down((600.0, 556.0), 20.0));
        e.mouse_move((310.0, 556.0), 20.02);
        assert!(e.mouse_up((310.0, 556.0), 20.5));
        let snowman = only_ball(&e);
        assert_eq!(snowman.stack_level, 1);
        assert_eq!(snowman.x, 300.0);
    }

    #[test]
    fn snowman_tiers_are_hit_targets() {
        let mut e = engine_with_ground();
        snow_deep(&mut e, 300.0, 8.0);
        snow_deep(&mut e, 600.0, 8.0);
        ball_at(&mut e, 300.0, 556.0, 0.0);
        ball_at(&mut e, 600.0, 556.0, 10.0);
        assert!(e.mouse_down((600.0, 556.0), 20.0));
        e.mouse_move((310.0, 556.0), 20.02);
        assert!(e.mouse_up((310.0, 556.0), 20.5));
        let (x, y, r) = (300.0, 556.0, only_ball(&e).radius);

        assert!(e.find_hit((x, y - r * 1.2)).is_some(), "middle tier");
        assert!(e.find_hit((x - 900.0, y - 900.0)).is_none(), "far away");
    }

    #[test]
    fn a_ball_rests_on_the_snow_and_follows_it() {
        let mut e = engine_with_ground();
        snow_deep(&mut e, 300.0, 8.0);
        ball_at(&mut e, 300.0, 556.0, 0.0);
        e.update(1.0 / 60.0, 0.6);
        let ball = only_ball(&e);
        assert!(ball.attached);
        let snow = depth(&e, 300);
        assert!((ball.y + ball.radius - (GROUND - snow * 0.7)).abs() < 0.6, "sunk a little into the layer: {}", ball.y);

        // More snow lands on the edge around it: the ball rides up.
        for i in 0..6 {
            e.add_snow(0, 300.0 + 24.0 + i as f32 * 3.0, 2.0, 1.0);
        }
        e.update(1.0 / 60.0, 2.0);
        assert!(only_ball(&e).y < ball.y - 0.5, "rose with the snow: {}", only_ball(&e).y);

        // Take the snow away and it comes back down.
        e.scoop_all(0, 300.0, 80.0);
        e.update(1.0 / 60.0, 3.0);
        let ground = GROUND - only_ball(&e).radius;
        assert!((only_ball(&e).y - ground).abs() < 0.6, "back on the bare edge: {}", only_ball(&e).y);
    }

    #[test]
    fn snow_lands_on_a_resting_ball_instead_of_the_edge() {
        let mut e = engine_with_ground();
        snow_deep(&mut e, 300.0, 8.0);
        ball_at(&mut e, 300.0, 556.0, 0.0);
        for _ in 0..30 {
            e.update(1.0 / 60.0, 0.0); // let it settle
        }
        assert!(only_ball(&e).attached);
        let (radius, snow) = (only_ball(&e).radius, depth(&e, 300));
        e.add_snow(0, 300.0, 1.0, 1.0);
        assert!(only_ball(&e).radius > radius, "the ball grew");
        assert_eq!(depth(&e, 300), snow, "the layer under it did not");
    }

    #[test]
    fn idle_snow_melts_and_vanishes() {
        let mut e = engine_with_ground();
        snow_at(&mut e, 300.0, 2.0);
        assert_eq!(depth(&e, 300), 2.4);

        // Not yet idle for long enough: nothing melts.
        for step in 0..60 {
            e.update(1.0 / 60.0, 30.0 + step as f64 / 60.0);
        }
        assert_eq!(depth(&e, 300), 2.4, "fresh snow keeps");

        // Past the delay (60 s since the last flake) it melts at 0.15 px/s.
        for step in 0..240 {
            e.update(1.0 / 60.0, 70.0 + step as f64 / 60.0);
        }
        let after = depth(&e, 300);
        assert!(after > 1.7 && after < 1.95, "about four seconds of melting: {after}");

        // Another 15 s or so brings it under a pixel, and then it is gone.
        for step in 0..1500 {
            e.update(1.0 / 60.0, 80.0 + step as f64 / 60.0);
        }
        assert!(e.blankets.is_empty(), "melted away");
        assert!(!e.has_visible_snow(), "with nothing left the overlay can idle");
    }

    #[test]
    fn fresh_snow_postpones_melting() {
        let mut e = engine_with_ground();
        snow_at(&mut e, 300.0, 2.0);
        for step in 0..240 {
            e.update(1.0 / 60.0, 80.0 + step as f64 / 60.0);
        }
        let melted = depth(&e, 300);
        e.add_snow(0, 300.0, 1.0, 85.0); // a flake lands
        for step in 0..240 {
            e.update(1.0 / 60.0, 86.0 + step as f64 / 60.0);
        }
        assert!(depth(&e, 300) > melted, "no melting for another minute: {}", depth(&e, 300));
    }

    #[test]
    fn dirty_rects_cover_the_changed_area() {
        let mut e = engine_with_ground();
        snow_at(&mut e, 300.0, 10.0); // 12 px deep at the centre
        let rects = e.take_dirty_rects();
        assert_eq!(rects.len(), 1);
        let r = rects[0];
        assert!(r.left <= 300 - 44 && r.right >= 300 + 45, "spans the spread: {r:?}");
        assert!(r.top <= 560 - 12 && r.bottom >= 560, "covers the depth and the edge: {r:?}");
        assert!(e.take_dirty_rects().is_empty(), "nothing changed since");

        e.scoop_all(0, 300.0, SCOOP_HALF_WIDTH);
        let rects = e.take_dirty_rects();
        assert_eq!(rects.len(), 1);
        assert!(rects[0].left <= 300 - 14 && rects[0].right >= 300 + 15 && rects[0].top <= 560 - 12, "{:?}", rects[0]);
    }

    #[test]
    fn toggle_off_clears_everything_and_idles() {
        let mut e = engine_with_ground();
        e.set_settings(Settings::default()); // snowfall on
        snow_at(&mut e, 300.0, 10.0);
        for _ in 0..20 {
            e.update(1.0 / 60.0, 1.0);
        }
        assert!(e.has_visible_snow());
        assert!(!e.flakes.is_empty() && !e.blankets.is_empty());
        assert!(!e.toggle());
        assert!(!e.has_visible_snow());
        assert!(e.flakes.is_empty() && e.objects.is_empty() && e.blankets.is_empty());
        assert!(e.toggle());
    }

    /// The invariant the frame loop relies on: repainting the dirty rectangles into last frame's
    /// picture gives exactly the picture a redraw from scratch would, wherever they differ.
    #[test]
    fn repainting_dirty_rects_matches_a_full_redraw() {
        const W: usize = 1000;
        const H: usize = 600;
        let mut e = engine_with_ground();
        e.set_surfaces(
            vec![
                Surface { id: WIN, top: TOP, spans: vec![(0.0, 420.0), (640.0, 1000.0)] },
                Surface { id: GROUND_ID, top: GROUND, spans: vec![(0.0, 1000.0)] },
            ],
            0.0,
        );
        e.set_settings(Settings::default()); // snowfall on
        e.fill_now(0.5);
        // The frame loop takes the changed rectangles every frame; do the same.
        let mut rects = Vec::new();
        for step in 0..90 {
            e.update(1.0 / 60.0, 1.0 + step as f64 / 60.0);
            rects = e.take_dirty_rects();
        }
        assert!(rects.len() > 100, "plenty of separate rectangles: {}", rects.len());

        let mut incremental = vec![BACKGROUND; W * H];
        let mut touched = vec![false; W * H];
        for rect in &rects {
            for y in rect.top.max(0)..rect.bottom.min(H as i32) {
                for x in rect.left.max(0)..rect.right.min(W as i32) {
                    incremental[y as usize * W + x as usize] = BACKGROUND;
                    touched[y as usize * W + x as usize] = true;
                }
            }
            e.draw_region(&mut incremental, W, *rect);
        }
        let mut full = vec![BACKGROUND; W * H];
        e.draw_region(&mut full, W, RectI::new(0, 0, W as i32, H as i32));

        let compared = touched.iter().filter(|&&t| t).count();
        assert!(compared > 1000, "a meaningful number of pixels was compared");
        for i in 0..W * H {
            if touched[i] {
                assert_eq!(incremental[i], full[i], "pixel ({}, {})", i % W, i / W);
            }
        }
    }

    #[test]
    fn a_region_finds_every_flake_in_it_wherever_they_are() {
        // One flake every 50 px, alternating between the largest ambient size and a small one.
        let mut e = engine_with_ground();
        let mut settings = Settings::default();
        settings.flake_amount = 20.0; // exactly as many as are put in by hand: none added, none dropped
        settings.wind_enabled = false;
        e.set_settings(settings);
        e.flakes.clear();
        for i in 0..20 {
            e.flakes.push(Flake { x: 25.0 + i as f32 * 50.0, y: 300.0, vx: 0.0, vy: 0.0, radius: if i % 2 == 0 { 14.0 } else { 5.0 }, is_burst: false });
        }
        e.update(0.0, 0.0); // sorts them; nothing moves in zero time
        let column = |e: &Engine, x: usize| {
            let mut buf = vec![BACKGROUND; 1000 * 600];
            e.draw_region(&mut buf, 1000, RectI::new(x as i32 - 2, 250, x as i32 + 2, 350));
            buf.iter().filter(|&&p| p != BACKGROUND).count()
        };
        for i in 0..20 {
            let x = 25 + i * 50;
            assert!(column(&e, x) > 0, "flake {i} at x={x} is drawn in its column");
            assert_eq!(column(&e, x + 25), 0, "nothing between the flakes");
        }
    }

    #[test]
    fn zero_snowfall_adds_nothing_and_keeps_what_is_there() {
        let mut e = engine_with_ground();
        snow_at(&mut e, 300.0, 10.0);
        for step in 0..120 {
            e.update(1.0 / 60.0, step as f64 / 60.0);
        }
        assert!(e.flakes.is_empty(), "no flakes fall at amount 0");
        assert!(depth(&e, 300) > 11.0, "the snow stays");

        // Raising the amount later starts the snow. Flakes only ever enter from the top edge:
        // until the screen has its first full population they wait above it, spread over a
        // screen's height, so they arrive in a steady stream and none falls in front of a window.
        let mut settings = Settings::default();
        settings.flake_amount = 30.0;
        settings.fall_speed = 0.0; // so that they stay where they started for this check
        settings.wind_enabled = false;
        e.set_settings(settings);
        for step in 0..8 {
            e.update(1.0 / 60.0, 2.0 + step as f64 / 60.0);
        }
        assert_eq!(e.flakes.len(), 30);
        assert!(e.flakes.iter().all(|f| f.y < 0.0), "the first population waits above the screen: nothing appears in front of the windows");
        let heights: Vec<f32> = e.flakes.iter().map(|f| f.y).collect();
        assert!(heights.iter().any(|&y| y < -400.0) && heights.iter().any(|&y| y > -200.0), "spread over the screen's height (600 here): {heights:?}");

        // Once the screen has its population, new flakes start just above the edge.
        let mut e = Engine::new(Settings { flake_amount: 8.0, ..settings }, 5);
        e.set_screen(1920.0, 1080.0);
        e.update(1.0 / 60.0, 0.0); // 8 flakes: the population, reached at once
        settings.flake_amount = 16.0;
        e.set_settings(settings);
        e.update(1.0 / 60.0, 1.0 / 60.0); // 8 more, the most that enter per frame
        // With no fall speed, a flake's velocity is just the gravity it has picked up so far:
        // one frame's worth marks the ones that entered in this frame (the list is kept in x order).
        let fresh: Vec<&Flake> = e.flakes.iter().filter(|f| f.vy < 0.9).collect();
        assert_eq!(fresh.len(), 8, "at most 8 flakes enter per frame");
        assert!(fresh.iter().all(|f| f.y < 0.0 && f.y > -25.0), "the new flakes enter just above the top edge: {fresh:?}");
    }

    #[test]
    fn a_flake_drifting_into_the_side_of_a_window_stays_outside() {
        // Wind drives a flake sideways under a window's top edge: without more it would cross the
        // window's side and go on falling in front of the window. The side is a wall.
        let mut settings = Settings::default();
        settings.flake_amount = 0.0;
        settings.wind_enabled = false;
        let mut e = Engine::new(settings, 42);
        e.set_screen(1000.0, 600.0);
        e.set_walls(vec![(200.0, 100.0, 800.0, 500.0)]);
        e.set_surfaces(vec![Surface { id: WIN, top: 100.0, spans: vec![(200.0, 800.0)] }, Surface { id: GROUND_ID, top: GROUND, spans: vec![(0.0, 1000.0)] }], 0.0);
        // (Injected flakes are marked as burst ones: with no snowfall set, ordinary ones are removed.)
        e.flakes.push(Flake { x: 198.0, y: 200.0, vx: 300.0, vy: 100.0, radius: 2.0, is_burst: true });
        for step in 0..60 {
            e.update(1.0 / 60.0, step as f64 / 60.0);
            let f = &e.flakes[0];
            assert!(f.x < 200.0, "stopped at the wall: x={} at step {step}", f.x);
        }
        let f = &e.flakes[0];
        assert!(f.y > 290.0, "it goes on falling along the wall: y={}", f.y);
        assert!(e.blankets.is_empty(), "nothing landed anywhere on the way");

        // The wind turns: the flake leaves the wall.
        e.flakes[0].vx = -120.0;
        e.update(1.0 / 60.0, 1.0);
        assert!(e.flakes[0].x < 197.5, "free to move away again: x={}", e.flakes[0].x);

        // A flake that starts inside a window, as the burst from a moved edge does, is left alone.
        e.flakes.push(Flake { x: 300.0, y: 200.0, vx: 60.0, vy: 100.0, radius: 2.0, is_burst: true });
        e.update(1.0 / 60.0, 2.0 / 60.0);
        assert!(e.flakes[1].x > 300.0 && e.flakes[1].y > 200.0, "a burst flake falls on as before: {:?}", e.flakes[1]);

        // Coming from above, a flake lands on the edge as before.
        e.flakes.push(Flake { x: 400.0, y: 50.0, vx: 30.0, vy: 200.0, radius: 2.0, is_burst: true });
        for step in 0..30 {
            e.update(1.0 / 60.0, 3.0 + step as f64 / 60.0);
        }
        let landed = e.blankets.iter().find(|b| b.surface_id == WIN).expect("it landed on the window's edge");
        assert!(landed.depth_at(407) > 0.0 && landed.depth_at(200) == 0.0, "on the edge where it came down: {}", landed.depth_at(407));
    }

    #[test]
    fn new_flakes_start_above_an_edge_that_lies_above_the_screen() {
        // A window dragged partly off the top of the screen has its top edge at y = -30. New
        // flakes start up to 20 pixels above the screen: started there, some would already be
        // below that edge and would fall in front of the window.
        let mut settings = Settings::default();
        settings.flake_amount = 20.0;
        settings.fall_speed = 0.0; // so that they stay where they started for this check
        settings.wind_enabled = false;
        let mut e = Engine::new(settings, 42);
        e.set_screen(1000.0, 600.0);
        e.set_surfaces(vec![Surface { id: WIN, top: -30.0, spans: vec![(0.0, 1000.0)] }, Surface { id: GROUND_ID, top: GROUND, spans: vec![(0.0, 1000.0)] }], 0.0);
        e.update(1.0 / 60.0, 0.0);
        assert!(e.flakes.iter().all(|f| f.y + f.radius <= -30.0), "above the edge, off-screen: {:?}", e.flakes);

        // Falling fast, they land on that edge rather than in front of the window.
        e.set_settings(Settings { fall_speed: 300.0, ..settings });
        for step in 0..120 {
            e.update(1.0 / 60.0, step as f64 / 60.0);
        }
        // (One that drifts past the screen's left edge has nothing left to land on and falls
        // off-screen.)
        let on_screen = |f: &&Flake| f.x >= 0.0;
        assert!(e.flakes.iter().filter(on_screen).all(|f| f.y + f.radius < -29.0), "nothing ever below the edge: {:?}", e.flakes);
        let layer = e.blankets.iter().find(|b| b.surface_id == WIN).expect("snow landed on the edge");
        assert!(layer.deepest > 0.0);
    }

    #[test]
    fn a_flake_starting_within_the_snow_on_an_edge_lands_on_it() {
        // New flakes start up to 20 pixels above the screen. Where an edge lies near the top of
        // the screen and the snow on it is deeper than that, a flake starts within the snow, below
        // its surface but above the edge line: going by crossings alone it would fall straight
        // through the snow and on, in front of the window.
        let mut e = engine_with_ground();
        e.set_surfaces(vec![Surface { id: WIN, top: 5.0, spans: vec![(200.0, 800.0)] }, Surface { id: GROUND_ID, top: GROUND, spans: vec![(0.0, 1000.0)] }], 0.0);
        for _ in 0..30 {
            e.add_snow(0, 300.0, 2.0, 0.0);
        }
        let level = 5.0 - e.snow_depth(WIN, 300.0);
        assert!(level < -20.0, "the snow reaches above the screen top: level {level}");
        e.flakes.push(Flake { x: 300.0, y: level + 1.0, vx: 0.0, vy: 100.0, radius: 2.0, is_burst: true });
        e.update(1.0 / 60.0, 1.0);
        assert!(e.flakes.is_empty(), "it landed at once: {:?}", e.flakes);
    }

    #[test]
    fn rng_is_deterministic_and_in_range() {
        let mut a = Rng::new(7);
        let mut b = Rng::new(7);
        for _ in 0..1000 {
            let (x, y) = (a.unit(), b.unit());
            assert_eq!(x, y);
            assert!((0.0..1.0).contains(&x));
        }
    }
}

