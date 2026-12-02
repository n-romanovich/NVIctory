//! Frame pacing: the title sets a frame interval and waits for each frame
//! to begin. Ours is a clock started by the first interval set, ticking
//! once per interval; the token is the frame number. Each event kind
//! (origin, vblank, flip) happens once per tick, so two waits for the same
//! kind never end on the same tick: the title polls the origin
//! with "token on time-out" (starting its next frame at once) and is paced
//! by a blocking wait for the flip before each present.
//!
//! shortcut: event offsets are ignored (every event is at the tick); tie
//! the clock to presentation if a title paces by them.
//!
//! `VICTORY_FRAME_INTERVAL_MS=<ms>` ticks at that interval whatever the
//! title sets (16.667: 60 a second; 0: no wait at all, every wait ends at
//! once); unset, the title's interval as before. The loader gives the title
//! the matching frame rate too (`victory_loader::frame_rate`), as the title
//! would otherwise keep to its 30 with a limiter of its own.
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crate::object::{HRESULT, S_FALSE, S_OK, This};

/// What a wait returns when its time is up first.
const TIMEOUT: HRESULT = S_FALSE;
/// The frame-origin event: the one that starts frames and makes tokens.
const ORIGIN: u32 = 0;
/// Make the frame's token even if the wait times out (the title starts the
/// frame early).
const TOKEN_ON_TIMEOUT: u32 = 2;
const SIXTIETH: Duration = Duration::from_micros(16_667);

/// `VICTORY_FRAME_INTERVAL_MS`: the interval asked for in place of the
/// title's (zero: no wait). Read once.
fn asked() -> Option<Duration> {
    static ASKED: std::sync::OnceLock<Option<Duration>> = std::sync::OnceLock::new();
    *ASKED.get_or_init(|| {
        let spec = std::env::var("VICTORY_FRAME_INTERVAL_MS").ok()?;
        let ms = parse_ms(&spec);
        match ms {
            Some(d) => tracing::info!(interval = ?d, "frame interval of ours in place of the title's (VICTORY_FRAME_INTERVAL_MS)"),
            None => tracing::warn!(spec, "VICTORY_FRAME_INTERVAL_MS: expected milliseconds from 0 to 1000; the title's interval kept"),
        }
        ms
    })
}

/// `16.667` → 16,667 us; 0 → zero; negative, more than a second or not a
/// number → `None`.
fn parse_ms(spec: &str) -> Option<Duration> {
    let ms = spec.trim().parse::<f64>().ok().filter(|ms| ms.is_finite() && (0.0..=1000.0).contains(ms))?;
    Some(Duration::from_nanos((ms * 1e6).round() as u64))
}

struct Clock {
    start: Instant,
    interval: Duration,
    /// The tick number at `start` (ticks go on across interval changes).
    first: u64,
}

static CLOCK: Mutex<Option<Clock>> = Mutex::new(None);
static FRAME: AtomicU64 = AtomicU64::new(0);

fn clock() -> std::sync::MutexGuard<'static, Option<Clock>> {
    CLOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// `VICTORY_FRAME_INTERVAL_US=<n>`: frames begin every `n` microseconds
/// whatever interval the title sets (16667: 60 a second, 8333: 120, 1000:
/// as fast as frames are made). The title sets 33,333 us (30 a second)
/// against the 60 Hz mode it is offered; it times its own frames with the
/// performance counter, so a shorter interval is a higher frame rate, not a
/// faster game. Values outside 1,000..=1,000,000 are ignored.
fn interval_override() -> Option<Duration> {
    static OVERRIDE: std::sync::OnceLock<Option<Duration>> = std::sync::OnceLock::new();
    *OVERRIDE.get_or_init(|| {
        let us = std::env::var("VICTORY_FRAME_INTERVAL_US").ok()?.trim().parse::<u64>().ok()?;
        let interval = (1_000..=1_000_000).contains(&us).then(|| Duration::from_micros(us));
        match interval {
            Some(interval) => tracing::info!(?interval, "VICTORY_FRAME_INTERVAL_US: frame interval overridden"),
            None => tracing::warn!(us, "VICTORY_FRAME_INTERVAL_US outside 1000..=1000000: ignored"),
        }
        interval
    })
}

/// Device method: a frame every `length` microseconds. The period is how
/// many intervals a frame may take to reach the display (pipeline depth),
/// not part of the rate.
pub(crate) extern "system" fn set_interval(
    _: This,
    _output: This,
    length: u32,
    period: u32,
    flags: u32,
) -> HRESULT {
    let asked_by_title = match length {
        0 => SIXTIETH,
        us => Duration::from_micros(u64::from(us)),
    };
    // VICTORY_FRAME_INTERVAL_MS first, then VICTORY_FRAME_INTERVAL_US.
    // The loader patches the title's own rate to the same interval, so its
    // limiter does not keep a 33.3 ms tick under a 1 ms clock.
    let interval = asked().or_else(interval_override).unwrap_or(asked_by_title);
    tracing::info!(?interval, title = ?asked_by_title, period, flags, "frame interval");
    // A new interval starts from now, after the last tick handed out.
    let first = LAST
        .iter()
        .map(|t| t.load(Ordering::Relaxed))
        .max()
        .unwrap_or(0);
    *clock() = Some(Clock {
        start: Instant::now(),
        interval,
        first,
    });
    S_OK
}

/// Device method: events are scheduled at every tick.
pub(crate) extern "system" fn schedule(
    _: This,
    _kind: u32,
    _offset: u32,
    _list: *const u8,
    _flags: u32,
) -> HRESULT {
    S_OK
}

/// Frames begun so far (frame waits that ended).
pub(crate) fn current() -> u64 {
    FRAME.load(Ordering::Relaxed)
}

/// For tests of what is done once a frame.
#[cfg(test)]
pub(crate) fn test_advance() {
    FRAME.fetch_add(1, Ordering::Relaxed);
}

/// Per event kind (origin, vblank, flip and later kinds): the last tick a
/// wait for it ended on.
static LAST: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

fn last(kind: u32) -> &'static AtomicU64 {
    &LAST[(kind as usize).min(LAST.len() - 1)]
}

/// The next tick after now and after the last one a wait for `kind` ended
/// on (an event happens once per tick: a wait woken a little early must not
/// let the next one end on the same tick), and how long until it.
fn next_tick(kind: u32) -> (u64, Duration) {
    let mut clock = clock();
    let c = clock.get_or_insert_with(|| Clock {
        start: Instant::now(),
        interval: asked().or_else(interval_override).unwrap_or(SIXTIETH),
        first: 0,
    });
    if c.interval.is_zero() {
        // No wait: every wait ends at once, on a tick of its own.
        let tick = last(kind).load(Ordering::Relaxed) + 1;
        return (tick, Duration::ZERO);
    }
    let elapsed = c.start.elapsed().as_nanos();
    let interval = c.interval.as_nanos().max(1);
    let tick =
        (c.first + (elapsed / interval + 1) as u64).max(last(kind).load(Ordering::Relaxed) + 1);
    let at = u128::from(tick - c.first) * interval;
    (
        tick,
        Duration::from_nanos(at.saturating_sub(elapsed) as u64),
    )
}

/// Device method: blocks until the next tick (or the time-out); an origin
/// wait then hands out the new frame's token. Other events keep the token
/// the title passes. Ticks are absolute (start plus whole intervals), so
/// lateness never accumulates.
pub(crate) extern "system" fn wait(
    _: This,
    kind: u32,
    timeout_ms: u32,
    _list: *const u8,
    flags: u32,
    token: *mut u64,
) -> HRESULT {
    let origin = kind == ORIGIN;
    // The pace that follows the frames ([`follow`]): an interval it decided on goes into the
    // clock here, before the tick is looked up.
    let paced = !origin && follow::on();
    if paced {
        follow::apply();
    }
    let (mut tick, mut wait) = next_tick(kind);
    let limit = Duration::from_millis(u64::from(timeout_ms));
    // A blocking wait for an event that has happened since the last wait
    // for it ended (a frame took longer than a tick) ends at once, on the
    // tick that passed: sleeping on to the next one cost 17 ms of every
    // 730 ms frame (run 58: "2.0 frame waits sleeping 16.8 ms"). Polls (a
    // time-out shorter than a tick) answer as before.
    // `VICTORY_LATE_WAITS=1` sleeps to the next tick, as before.
    static SLEEP: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if !*SLEEP.get_or_init(|| std::env::var_os("VICTORY_LATE_WAITS").is_some_and(|v| v == "1"))
        && limit >= wait
        && tick > last(kind).load(Ordering::Relaxed) + 1
    {
        tick -= 1;
        wait = Duration::ZERO;
    }
    let _called = crate::timeline::span("the title's frame wait");
    let hr = if wait > limit {
        std::thread::sleep(limit);
        TIMEOUT
    } else {
        if !wait.is_zero() {
            std::thread::sleep(wait);
        }
        last(kind).fetch_max(tick, Ordering::Relaxed);
        if paced {
            follow::released();
        }
        S_OK
    };
    #[cfg(all(windows, feature = "diagnostics"))]
    {
        use crate::copystat::{C, add};
        add(C::PaceWaits, 1);
        add(C::PaceUs, wait.min(limit).as_micros() as u64);
    }
    // A frame begun on a time-out takes no tick: its flip still does.
    if origin && (hr == S_OK || flags & TOKEN_ON_TIMEOUT != 0) {
        // Tokens count frames (consecutive), not ticks.
        let frame = FRAME.fetch_add(1, Ordering::Relaxed) + 1;
        pace::begun();
        if !token.is_null() {
            // SAFETY: checked non-null; the title passes its token.
            unsafe { token.write(frame) };
        }
    }
    #[cfg(feature = "diagnostics")]
    tracing::debug!(
        kind,
        timeout_ms,
        flags,
        hr,
        tick,
        wait_us = wait.as_micros() as u64,
        frame = current(),
        "frame wait"
    );
    hr
}

/// A frame rate that follows what the scene holds (`VICTORY_PACE=1`, `play --smooth`; off
/// unless set).
///
/// The clock ticks at the interval asked for, 60 a second in an uncapped run. Frames that take
/// longer than a tick go on the moment they are ready, so a scene that makes 31 a second is
/// shown as it comes: one frame to the next differed by 5.7 to 7.2 ms on average in the
/// prologue's cell on an RTX 3090 Ti, with frames over 50 ms behind every swing of the camera.
/// At a fixed 28 a second (`--fps 28`) the same walk differed by 3.0 ms and had half the frames
/// over 50 ms: most frames were ready before their tick and waited for it. But 28 is that
/// room's number: at the cell's window the scene holds 33, in the first house 26.
///
/// So a whole rate is held and stepped by how the frames keep it. A frame is late when it
/// took 6 % longer than the interval held. Every sixty frames:
///
/// - at the clock's own rate, six in ten late: the highest whole rate that leaves a tenth of
///   room over what they took (their median);
/// - holding a rate, six in ten late: two rates down, or to what they took if that is lower;
///   three in ten late: one rate down;
/// - fewer than one in twelve late, twice in a row: one rate up; then two, then four at a time
///   while the frames go on keeping them (a scene's load leaves the rate far under what the
///   scene then holds: one rate at a time took three minutes from 18 to 31). A rate that was
///   late at once is not tried again for half a minute, twice as long each time it fails (four
///   minutes at most), and the steps are single again.
///
/// The title is told each rate, as `--fps` tells it: it keeps its frame time in its own data
/// (found by the loader, title build 1.0.2.1 only) and its limiter then paces the frames where
/// they begin, which is what makes lateness say something: with the clock alone held to
/// 35.7 ms and the title left at 60 the walk differed by 4.4 ms, with the title told too by
/// 3.7 (a diagnostics build).
///
/// Three earlier forms did not hold. One changed the interval every twelve frames by how many
/// frames were late and how long the others had waited, the title left at 60: it swung between
/// 16.7 and 37 ms (frames reach the wait in pairs then, and a full pipeline hides what it could
/// do). One measured the scene for sixteen frames at the clock's own interval twice a minute:
/// the title is slow to speed up again, each measurement found little more than the rate held
/// before it, and the cell that holds 31 a second ran at 19 to 26. One made the rate of the
/// time the layer's side works on a frame: held, that work is a fifth less than the frame
/// needs (another limit, the title's own threads, is as near), so it asked for 34 to 37 a
/// second, was late, fell back, and changed rate 67 times in four minutes (28.8 a second,
/// 4.9 ms from one frame to the next, as many frames over 50 ms as uncapped).
///
/// It never goes over the rate asked for (`--fps`, or the 60 of an uncapped run), so a cap
/// still holds and a light scene runs at the clock's own rate. A change moves the clock's ticks
/// to begin at the last frame's, so no frame waits longer for it. Frames of a quarter second
/// and more (a loading screen, a pause) are not counted.
mod follow {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    /// Frames between decisions.
    const EVERY: usize = 60;
    /// The lowest rate it goes to, frames a second.
    const SLOWEST: u32 = 10;
    /// Decisions in a row with hardly a late frame before a higher rate is tried, and the
    /// most rates gone up at once.
    const CALM: u32 = 2;
    const STRIDE: u32 = 4;

    /// Where the title keeps its frame time in microseconds (0: not known).
    static TITLE_FRAME_US: AtomicUsize = AtomicUsize::new(0);

    pub(super) fn title_at(address: usize) {
        TITLE_FRAME_US.store(address, Ordering::Relaxed);
    }

    /// Tells the title the rate of an interval of `ms`, as the frame time it makes of a rate
    /// itself (a single-precision division, truncated).
    fn tell_title(ms: f64) {
        let at = TITLE_FRAME_US.load(Ordering::Relaxed);
        if at != 0 && ms > 0.0 {
            let rate = (1000.0 / ms).round().clamp(1.0, 999.0) as f32;
            // SAFETY: the loader found the title's frame time there (its build was checked by
            // the code that reads it); a word of title data, read by the title once a frame.
            unsafe { (at as *mut u32).write_volatile((1_000_000.0_f32 / rate) as u32) };
        }
    }

    struct Follow {
        /// The clock's own interval (what was asked for, or the title's), ms; ours now; and one
        /// decided on that is not in the clock yet.
        floor: f64,
        now: f64,
        next: Option<f64>,
        /// When the last wait ended.
        released: Option<Instant>,
        /// The frames since the last decision: ms from one wait's end to the next.
        took: [f32; EVERY],
        seen: usize,
        /// Decisions in a row with hardly a late frame; the rates the next step up takes; the
        /// decisions since the rate last went up (`u32::MAX`: it did not); and the rate not to
        /// try before a time, with the wait that put it there in seconds.
        calm: u32,
        stride: u32,
        since_rise: u32,
        avoid: Option<(u32, Instant, u64)>,
        /// For the line every five seconds: frames, of them late; and the rates stepped down
        /// and up since the start.
        since: Option<Instant>,
        frames: u32,
        late: u32,
        downs: u32,
        ups: u32,
    }

    static FOLLOW: Mutex<Follow> = Mutex::new(Follow {
        floor: 0.0,
        now: 0.0,
        next: None,
        released: None,
        took: [0.0; EVERY],
        seen: 0,
        calm: 0,
        stride: 1,
        since_rise: u32::MAX,
        avoid: None,
        since: None,
        frames: 0,
        late: 0,
        downs: 0,
        ups: 0,
    });

    fn lock() -> std::sync::MutexGuard<'static, Follow> {
        FOLLOW.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn on() -> bool {
        static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *ON.get_or_init(|| std::env::var("VICTORY_PACE").is_ok_and(|v| !matches!(v.trim(), "" | "0")))
    }

    /// Whether a frame that took `took` ms was late for an interval of `interval`.
    fn is_late(took: f64, interval: f64) -> bool {
        took > interval * 1.06
    }

    /// The rate after a decision (`None`: the clock's own, `own` a second). `held`: the rate
    /// held; `late`: the share of the last frames late for it; `median`: what they took, ms;
    /// `rise`: the rates to go up by now (0: none).
    pub(super) fn decide(held: Option<u32>, own: u32, late: f64, median: f64, rise: u32) -> Option<u32> {
        let of = |ms: f64| (1000.0 / ms.max(0.001)).floor().clamp(f64::from(SLOWEST), f64::from(own)) as u32;
        let rate = match held {
            None if late >= 0.6 => of(median * 1.10),
            None => own,
            Some(r) if late >= 0.6 => r.saturating_sub(2).min(of(median * 1.05)).max(SLOWEST),
            Some(r) if late >= 0.3 => r.saturating_sub(1).max(SLOWEST),
            Some(r) => r + rise,
        };
        (rate < own).then_some(rate)
    }

    /// Puts an interval decided on into the clock, its ticks beginning at the last frame's, and
    /// tells the title; and takes the clock's interval as the floor when another set it (the
    /// start, the title).
    pub(super) fn apply() {
        let mut f = lock();
        let mut clock = super::clock();
        let Some(c) = clock.as_mut() else { return };
        if c.interval.is_zero() {
            return;
        }
        let theirs = c.interval.as_secs_f64() * 1e3;
        if f.next.is_none() && (theirs - f.now).abs() > 0.0005 {
            f.floor = theirs;
            if f.released.is_none() || f.now < theirs {
                f.now = theirs;
            } else {
                f.next = Some(f.now);
            }
        }
        if let (Some(next), Some(released)) = (f.next.take(), f.released) {
            if (next - theirs).abs() > 0.0005 {
                let first = super::LAST.iter().map(|t| t.load(Ordering::Relaxed)).max().unwrap_or(0);
                *c = super::Clock { start: released, interval: Duration::from_secs_f64(next / 1e3), first };
            }
            f.now = next;
            tell_title(next);
        }
    }

    /// A blocking wait before a present ended.
    pub(super) fn released() {
        if !on() {
            return;
        }
        let at = Instant::now();
        let mut f = lock();
        let Some(last) = f.released.replace(at) else {
            f.since = Some(at);
            return;
        };
        let took = (at - last).as_secs_f64() * 1e3;
        if took >= 250.0 || f.now == 0.0 {
            return;
        }
        let i = f.seen;
        f.took[i] = took as f32;
        f.seen += 1;
        f.frames += 1;
        f.late += u32::from(is_late(took, f.now));
        if f.seen == EVERY {
            f.seen = 0;
            let late = f.took.iter().filter(|t| is_late(f64::from(**t), f.now)).count() as f64 / EVERY as f64;
            let mut sorted = f.took;
            sorted.sort_by(f32::total_cmp);
            let median = f64::from(sorted[EVERY / 2]);
            let own = (1000.0 / f.floor).round() as u32;
            let held = ((f.now - f.floor).abs() > 0.0005).then(|| (1000.0 / f.now).round() as u32);
            f.calm = if late < 1.0 / 12.0 { f.calm + 1 } else { 0 };
            f.since_rise = f.since_rise.saturating_add(1);
            if f.avoid.is_some_and(|(_, until, _)| at >= until) {
                // (Its wait stays, to be doubled if the rate fails again within as long.)
                f.avoid = f.avoid.filter(|(_, until, wait)| at < *until + Duration::from_secs(*wait));
            }
            // A step up stops under a rate that waits to be tried again.
            let rise = match (held, f.avoid) {
                (Some(r), _) if f.calm < CALM || r >= own => 0,
                (Some(r), Some((rate, until, _))) if at < until && rate > r => f.stride.min(rate - r - 1),
                (Some(_), _) => f.stride,
                (None, _) => 0,
            };
            let next = decide(held, own, late, median, rise);
            if next != held {
                let went_up = match (held, next) {
                    (Some(a), Some(b)) => b > a,
                    (Some(_), None) => true,
                    _ => false,
                };
                if went_up {
                    f.ups += 1;
                    f.since_rise = 0;
                    f.stride = (f.stride * 2).min(STRIDE);
                } else {
                    f.stride = 1;
                    f.downs += 1;
                    // Late at once after a step up: that rate waits before it is tried again.
                    if f.since_rise <= 2
                        && let Some(failed) = held
                    {
                        let wait = match f.avoid {
                            Some((rate, _, wait)) if rate == failed => (wait * 2).min(240),
                            _ => 30,
                        };
                        f.avoid = Some((failed, at + Duration::from_secs(wait), wait));
                    }
                    f.since_rise = u32::MAX;
                }
                f.calm = 0;
                f.next = Some(next.map_or(f.floor, |r| (1000.0 / f64::from(r)).max(f.floor)));
            } else {
                // (The title may have made its frame time anew from its settings.)
                tell_title(f.now);
            }
        }
        if f.since.is_some_and(|s| at - s >= Duration::from_secs(5)) {
            tracing::info!(
                target: "victory_gpu::pace",
                "the pace follows the frames (VICTORY_PACE=0: off): {:.0} frames a second held now ({:.1} ms; the clock's own {:.1}); \
                 of {} frames {} were late for it; {} steps down and {} up since the start",
                1000.0 / f.next.unwrap_or(f.now).max(0.001),
                f.next.unwrap_or(f.now),
                f.floor,
                f.frames,
                f.late,
                f.downs,
                f.ups
            );
            (f.since, f.frames, f.late) = (Some(at), 0, 0);
        }
    }

    #[cfg(test)]
    mod tests {
        use super::decide;

        #[test]
        fn a_rate_is_found_and_stepped_by_how_many_frames_are_late_for_it() {
            // An uncapped clock and frames of 32.3 ms, all late for 60 a second: 28, a tenth of
            // room over them. Frames that keep the clock's rate keep it.
            assert_eq!(decide(None, 60, 1.0, 32.3, 0), Some(28));
            assert_eq!(decide(None, 60, 0.1, 16.7, 0), None);
            assert_eq!(decide(None, 60, 0.5, 20.0, 0), None);
            // Holding 28: three in ten late, one down; six in ten, two down, or to what they
            // took.
            assert_eq!(decide(Some(28), 60, 0.3, 36.0, 0), Some(27));
            assert_eq!(decide(Some(28), 60, 0.7, 37.0, 0), Some(25));
            assert_eq!(decide(Some(28), 60, 0.9, 50.0, 0), Some(19));
            // Hardly any late: it stays until a higher rate may be tried, then goes up by as
            // many rates as it may.
            assert_eq!(decide(Some(28), 60, 0.02, 35.7, 0), Some(28));
            assert_eq!(decide(Some(28), 60, 0.02, 35.7, 1), Some(29));
            assert_eq!(decide(Some(18), 60, 0.0, 55.6, 4), Some(22));
            // Late frames are not a reason to rise, whatever is allowed.
            assert_eq!(decide(Some(28), 60, 0.4, 35.7, 4), Some(27));
            // Up to the clock's own rate and not past it; a cap of 30 is not undercut.
            assert_eq!(decide(Some(59), 60, 0.0, 16.9, 1), None);
            assert_eq!(decide(Some(57), 60, 0.0, 17.5, 4), None);
            assert_eq!(decide(Some(29), 30, 0.0, 34.5, 1), None);
            assert_eq!(decide(None, 30, 1.0, 36.0, 0), Some(25));
            // Never under ten a second.
            assert_eq!(decide(Some(11), 60, 1.0, 400.0, 0), Some(10));
            assert_eq!(decide(None, 60, 1.0, 400.0, 0), Some(10));
        }
    }
}

/// Where the title keeps its frame time (microseconds), for the pace that follows the frames
/// ([`follow`]) to tell it the rate held. The loader gives it for a title build whose reads of
/// the frame rate it found.
pub fn title_frame_time_at(address: usize) {
    follow::title_at(address);
}

/// How even the frames are (`VICTORY_TIMER_LOG=1`): the times between frame
/// beginnings, logged every 5 s by bands, with the pairs of a short frame
/// next to a long one (a 16/33 alternation shows as many of them).
mod pace {
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    /// Upper edges of the bands, in milliseconds (the last band is open).
    const BANDS: [f64; 6] = [12.0, 20.0, 28.0, 38.0, 55.0, 70.0];

    struct Stats {
        since: Instant,
        last: Option<Instant>,
        last_ms: f64,
        bands: [u32; 7],
        sum_ms: f64,
        max_ms: f64,
        n: u32,
        alternations: u32,
    }

    static STATS: Mutex<Option<Stats>> = Mutex::new(None);

    fn on() -> bool {
        static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *ON.get_or_init(|| std::env::var("VICTORY_TIMER_LOG").is_ok_and(|v| v.trim() == "1"))
    }

    pub(super) fn begun() {
        if !on() {
            return;
        }
        let now = Instant::now();
        let mut stats = STATS.lock().unwrap_or_else(|e| e.into_inner());
        let s = stats.get_or_insert_with(|| Stats {
            since: now,
            last: None,
            last_ms: 0.0,
            bands: [0; 7],
            sum_ms: 0.0,
            max_ms: 0.0,
            n: 0,
            alternations: 0,
        });
        if let Some(last) = s.last.replace(now) {
            let ms = (now - last).as_secs_f64() * 1e3;
            let band = BANDS.iter().position(|&edge| ms < edge).unwrap_or(BANDS.len());
            s.bands[band] += 1;
            s.sum_ms += ms;
            s.max_ms = s.max_ms.max(ms);
            if s.n > 0 && (ms < 20.0 && s.last_ms > 28.0 || ms > 28.0 && s.last_ms < 20.0) {
                s.alternations += 1;
            }
            s.last_ms = ms;
            s.n += 1;
        }
        if now - s.since >= Duration::from_secs(5) && s.n > 0 {
            tracing::info!(
                frames = s.n,
                mean_ms = format_args!("{:.2}", s.sum_ms / f64::from(s.n)),
                max_ms = format_args!("{:.1}", s.max_ms),
                bands = ?s.bands,
                alternations = s.alternations,
                "frame pacing: times between frame beginnings (bands <12, <20, <28, <38, <55, <70, more ms)"
            );
            s.since = now;
            s.bands = [0; 7];
            s.sum_ms = 0.0;
            s.max_ms = 0.0;
            s.n = 0;
            s.alternations = 0;
        }
    }
}

/// Device method: no statistics are kept, so none are returned.
pub(crate) extern "system" fn statistics(
    _: This,
    _token: u64,
    _kinds: u32,
    count: *mut u32,
    _out: *mut u8,
) -> HRESULT {
    if !count.is_null() {
        // SAFETY: checked non-null.
        unsafe { count.write(0) };
    }
    S_OK
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_switch_reads_milliseconds() {
        assert_eq!(parse_ms("16.667"), Some(Duration::from_micros(16_667)));
        assert_eq!(parse_ms(" 8.333 "), Some(Duration::from_micros(8_333)));
        assert_eq!(parse_ms("0"), Some(Duration::ZERO));
        assert_eq!(parse_ms("-1"), None);
        assert_eq!(parse_ms("1001"), None);
        assert_eq!(parse_ms("NaN"), None);
        assert_eq!(parse_ms("fast"), None);
    }

    #[test]
    fn waits_end_on_ticks_and_count_frames() {
        let null = std::ptr::null();
        assert_eq!(set_interval(null, null, 2_000, 1, 0), S_OK);
        let mut first = 0;
        assert_eq!(wait(null, 0, 1_000, std::ptr::null(), 0, &mut first), S_OK);
        let before = Instant::now();
        let mut second = 0;
        assert_eq!(wait(null, 0, 1_000, std::ptr::null(), 0, &mut second), S_OK);
        assert!(second > first);
        // At the tick, not at the time-out (a busy PC may wake it late).
        assert!(before.elapsed() <= Duration::from_millis(500));
        assert_eq!(wait(null, 0, 0, std::ptr::null(), 0, &mut second), TIMEOUT);
        // Tokens count frames, a frame started early on a time-out too.
        let mut early = 0;
        let flags = TOKEN_ON_TIMEOUT;
        assert_eq!(
            wait(null, 0, 0, std::ptr::null(), flags, &mut early),
            TIMEOUT
        );
        let mut next = 0;
        assert_eq!(wait(null, 0, 1_000, std::ptr::null(), 0, &mut next), S_OK);
        assert!(early == second + 1 && next == early + 1);
        assert!(LAST[0].load(Ordering::Relaxed) >= 2);

        // The title's loop (the clock is global, so in the same test): an
        // origin poll that times out (and starts the frame), then a
        // blocking flip wait. Each flip takes its own tick.
        const FLIP: u32 = 2;
        // (The ticks are far apart, and it may take a few tries: a busy PC
        // wakes a wait tens of milliseconds late at times.)
        assert_eq!(set_interval(null, null, 60_000, 3, 0), S_OK);
        let mut token = 0;
        let mut four = || -> Vec<u64> {
            (0..4)
                .map(|_| {
                    let _ = wait(null, 0, 0, std::ptr::null(), TOKEN_ON_TIMEOUT, &mut token);
                    assert_eq!(
                        wait(null, FLIP, u32::MAX, std::ptr::null(), 0, &mut token),
                        S_OK
                    );
                    LAST[2].load(Ordering::Relaxed)
                })
                .collect()
        };
        let mut flips = four();
        for _ in 0..10 {
            if flips.windows(2).all(|w| w[1] == w[0] + 1) {
                break;
            }
            flips = four();
        }
        assert!(flips.windows(2).all(|w| w[1] == w[0] + 1), "{flips:?}");
        // Even when a flip wait begins on the tick another just ended on.
        let (tick, _) = next_tick(FLIP);
        assert!(tick > flips[3]);
    }
}
