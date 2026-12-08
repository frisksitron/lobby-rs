//! Unified-slot motion for the sidebar member list (Hybrid Clamped Portal).
//!
//! Every Member keeps a stable slot coordinate across Voice join and leave while the purple Voice
//! backdrop animates behind Slot 0..=k on the exact same ease-out curve. Short moves (<= 2 slots)
//! glide continuously; long Voice jumps (>= 3 slots) lift and fade out over a short travel and
//! settle into their destination slot, while displaced rows glide smoothly by +/-1 slot.

use std::time::{Duration, Instant};

use lobby_protocol::UserId;
use rustc_hash::{FxHashMap, FxHashSet};

use super::member_list::MemberGroups;
use crate::components::member_row::{
    COMPACT_ROW_HEIGHT, MEMBER_ROW_GAP, MEMBER_ROW_STRIDE, VOICE_TRANSITION,
};
use crate::ui::motion::ease_out;

/// Jumps at or above this slot distance use a clamped portal instead of crossing the whole list.
const PORTAL_MIN_SLOTS: f32 = 2.6;
/// Short vertical travel during each half of a clamped portal jump, in design pixels.
const PORTAL_TRAVEL: f32 = 34.;
/// Fraction of `VOICE_TRANSITION` spent lifting out before settling in at the destination.
const PORTAL_SPLIT: f32 = 0.36;
/// Fraction of `VOICE_TRANSITION` for the arriving row to fade back to full opacity.
const PORTAL_FADE_IN: f32 = 0.32;
/// Starting opacity for a Member newly arriving in the Lobby list.
const NEW_MEMBER_ALPHA: f32 = 0.2;
const EPSILON: f32 = 0.01;

#[derive(Clone, Copy, Debug)]
struct Tween {
    start: f32,
    target: f32,
    started: Instant,
    duration: Duration,
}

impl Tween {
    fn settled(value: f32, now: Instant) -> Self {
        Self {
            start: value,
            target: value,
            started: now,
            duration: Duration::ZERO,
        }
    }

    fn from_to(start: f32, target: f32, now: Instant, duration: Duration) -> Self {
        if duration.is_zero() || (target - start).abs() < EPSILON {
            return Self::settled(target, now);
        }
        Self {
            start,
            target,
            started: now,
            duration,
        }
    }

    fn value(&self, now: Instant) -> f32 {
        if self.duration.is_zero() {
            return self.target;
        }
        let elapsed = now.saturating_duration_since(self.started);
        if elapsed >= self.duration {
            return self.target;
        }
        let p = elapsed.as_secs_f32() / self.duration.as_secs_f32();
        self.start + (self.target - self.start) * ease_out(p)
    }

    fn retarget(&mut self, next: f32, now: Instant, duration: Duration) {
        if (next - self.target).abs() < EPSILON {
            if duration.is_zero() {
                *self = Self::settled(next, now);
            }
            return;
        }
        let cur = self.value(now);
        *self = Self::from_to(cur, next, now, duration);
    }

    fn snap(&mut self, value: f32, now: Instant) {
        *self = Self::settled(value, now);
    }

    fn is_active(&self, now: Instant) -> bool {
        !self.duration.is_zero()
            && (self.target - self.start).abs() >= EPSILON
            && now.saturating_duration_since(self.started) < self.duration
    }
}

#[derive(Clone, Copy, Debug)]
struct Portal {
    from_y: f32,
    to_y: f32,
    started: Instant,
    duration: Duration,
}

impl Portal {
    fn sample(&self, now: Instant) -> Option<(f32, f32)> {
        if self.duration.is_zero() {
            return None;
        }
        let elapsed = now.saturating_duration_since(self.started);
        if elapsed >= self.duration {
            return None;
        }
        let p = (elapsed.as_secs_f32() / self.duration.as_secs_f32()).clamp(0., 1.);
        let dir = if self.to_y >= self.from_y { 1. } else { -1. };
        if p < PORTAL_SPLIT {
            let t = p / PORTAL_SPLIT;
            let y = self.from_y + dir * PORTAL_TRAVEL * (t * t);
            Some((y, (1. - t).clamp(0., 1.)))
        } else {
            let t = ease_out((p - PORTAL_SPLIT) / (1. - PORTAL_SPLIT));
            let y = self.to_y - dir * PORTAL_TRAVEL * (1. - t);
            let opacity = ((p - PORTAL_SPLIT) / PORTAL_FADE_IN).clamp(0., 1.);
            Some((y, opacity))
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct RowTrack {
    y: Tween,
    voice_t: Tween,
    arrive: Tween,
    portal: Option<Portal>,
    in_voice: bool,
    traveling: bool,
}

/// Visual pose of one Member row at the current animation instant.
#[derive(Clone, Copy, Debug)]
pub struct RowPose {
    pub y: f32,
    pub voice_t: f32,
    pub opacity: f32,
    /// True while a row that flipped Voice membership glides across neighbors on a short jump.
    pub lifted: bool,
}

pub struct MemberMotion {
    initialized: bool,
    box_h: Tween,
    box_outset: Tween,
    rows: FxHashMap<UserId, RowTrack>,
}

impl MemberMotion {
    pub fn new(now: Instant) -> Self {
        Self {
            initialized: false,
            box_h: Tween::settled(0., now),
            box_outset: Tween::settled(0., now),
            rows: FxHashMap::default(),
        }
    }

    pub fn reset(&mut self, now: Instant) {
        self.initialized = false;
        self.box_h = Tween::settled(0., now);
        self.box_outset = Tween::settled(0., now);
        self.rows.clear();
    }

    /// Synchronises target slots and Voice membership with the latest `groups`. Idempotent when
    /// called on unchanged frames while an animation is already in flight.
    pub fn sync(
        &mut self,
        groups: &MemberGroups,
        has_header: bool,
        now: Instant,
        reduce_motion: bool,
    ) {
        let snap = !self.initialized || reduce_motion;
        let duration = if snap {
            Duration::ZERO
        } else {
            VOICE_TRANSITION
        };
        let box_rows = usize::from(has_header) + groups.in_voice.len();
        let target_box_h = if box_rows == 0 {
            0.
        } else {
            box_rows as f32 * COMPACT_ROW_HEIGHT + (box_rows - 1) as f32 * MEMBER_ROW_GAP
        };
        let target_outset = if groups.in_voice.is_empty() { 0. } else { 1. };
        if snap {
            self.box_h.snap(target_box_h, now);
            self.box_outset.snap(target_outset, now);
        } else {
            self.box_h.retarget(target_box_h, now, duration);
            self.box_outset.retarget(target_outset, now, duration);
        }

        let slot_offset = usize::from(has_header);
        let mut seen = FxHashSet::with_capacity_and_hasher(
            groups.in_voice.len() + groups.online.len() + groups.offline.len(),
            Default::default(),
        );
        let ordered = groups
            .in_voice
            .iter()
            .map(|r| (true, r))
            .chain(groups.online.iter().map(|r| (false, r)))
            .chain(groups.offline.iter().map(|r| (false, r)));

        for (idx, (in_voice, row)) in ordered.enumerate() {
            seen.insert(row.id.clone());
            let target_y = (slot_offset + idx) as f32 * MEMBER_ROW_STRIDE;
            let target_v = if in_voice { 1. } else { 0. };

            if let Some(track) = self.rows.get_mut(&row.id) {
                if snap {
                    track.y.snap(target_y, now);
                    track.voice_t.snap(target_v, now);
                    track.arrive.snap(1., now);
                    track.portal = None;
                    track.in_voice = in_voice;
                    track.traveling = false;
                    continue;
                }
                let flipped_voice = track.in_voice != in_voice;
                let moved = (target_y - track.y.target).abs() >= EPSILON;
                if flipped_voice || moved {
                    let from_y = track
                        .portal
                        .and_then(|p| p.sample(now))
                        .map_or_else(|| track.y.value(now), |(y, _)| y);
                    let slot_dist = (target_y - from_y).abs() / MEMBER_ROW_STRIDE;
                    track.in_voice = in_voice;
                    track.voice_t.retarget(target_v, now, duration);
                    if flipped_voice && slot_dist >= PORTAL_MIN_SLOTS {
                        track.portal = Some(Portal {
                            from_y,
                            to_y: target_y,
                            started: now,
                            duration,
                        });
                        track.y.snap(target_y, now);
                        track.traveling = true;
                    } else {
                        if track.portal.take().is_some() {
                            track.y.snap(from_y, now);
                        }
                        if flipped_voice && slot_dist > 0.25 {
                            track.traveling = true;
                        } else if !flipped_voice && !track.y.is_active(now) {
                            track.traveling = false;
                        }
                        track.y.retarget(target_y, now, duration);
                    }
                }
            } else {
                let arrive = if snap || row.is_me {
                    Tween::settled(1., now)
                } else {
                    Tween::from_to(NEW_MEMBER_ALPHA, 1., now, duration)
                };
                self.rows.insert(
                    row.id.clone(),
                    RowTrack {
                        y: Tween::settled(target_y, now),
                        voice_t: Tween::settled(target_v, now),
                        arrive,
                        portal: None,
                        in_voice,
                        traveling: false,
                    },
                );
            }
        }
        self.rows.retain(|id, _| seen.contains(id));
        self.initialized = true;
    }

    pub fn box_height(&self, now: Instant) -> f32 {
        self.box_h.value(now)
    }

    pub fn box_outset(&self, now: Instant) -> f32 {
        self.box_outset.value(now)
    }

    pub fn pose(&self, id: &UserId, fallback_y: f32, in_voice: bool, now: Instant) -> RowPose {
        let Some(track) = self.rows.get(id) else {
            return RowPose {
                y: fallback_y,
                voice_t: if in_voice { 1. } else { 0. },
                opacity: 1.,
                lifted: false,
            };
        };
        let arrive = track.arrive.value(now);
        let voice_t = track.voice_t.value(now).clamp(0., 1.);
        if let Some((y, opacity)) = track.portal.and_then(|p| p.sample(now)) {
            return RowPose {
                y,
                voice_t,
                opacity: (opacity * arrive).clamp(0., 1.),
                lifted: false,
            };
        }
        let y = track.y.value(now);
        let lifted = track.traveling && track.y.is_active(now);
        RowPose {
            y,
            voice_t,
            opacity: arrive.clamp(0., 1.),
            lifted,
        }
    }

    pub fn is_row_animating(&self, id: &UserId, now: Instant) -> bool {
        let Some(track) = self.rows.get(id) else {
            return false;
        };
        track.y.is_active(now)
            || track.voice_t.is_active(now)
            || track.arrive.is_active(now)
            || track.portal.is_some_and(|p| p.sample(now).is_some())
    }

    pub fn is_animating(&self, now: Instant) -> bool {
        self.box_h.is_active(now)
            || self.box_outset.is_active(now)
            || self.rows.values().any(|t| {
                t.y.is_active(now)
                    || t.voice_t.is_active(now)
                    || t.arrive.is_active(now)
                    || t.portal.is_some_and(|p| p.sample(now).is_some())
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::components::{MemberRowModel, member_row::VOICE_BOX_OUTSET};
    use lobby_protocol::{Presence, VoiceState};

    fn uid(name: &str) -> UserId {
        let mut h: u128 = 0;
        for b in name.bytes() {
            h = h.wrapping_mul(131).wrapping_add(u128::from(b));
        }
        format!("usr_{:024x}", h & ((1u128 << 96) - 1))
            .parse()
            .unwrap()
    }

    fn row(id: &str, is_me: bool, in_voice: bool) -> MemberRowModel {
        MemberRowModel {
            id: uid(id),
            name: id.to_owned().into(),
            avatar: None,
            is_me,
            presence: Presence::Online,
            voice: in_voice.then_some(VoiceState {
                joining: false,
                muted: false,
                deafened: false,
                speaking: false,
                screen_share: None,
            }),
            sharing: false,
            tile: None,
            owner: false,
        }
    }

    fn groups_with(in_voice: &[(&str, bool)], online: &[(&str, bool)]) -> MemberGroups {
        MemberGroups {
            known: true,
            in_voice: in_voice.iter().map(|&(n, me)| row(n, me, true)).collect(),
            online: online.iter().map(|&(n, me)| row(n, me, false)).collect(),
            offline: Vec::new(),
        }
    }

    #[test]
    fn solo_join_and_leave_move_no_rows() {
        let t0 = Instant::now();
        let mut m = MemberMotion::new(t0);
        let idle = groups_with(&[], &[("me", true), ("bob", false)]);
        m.sync(&idle, true, t0, false);
        assert_eq!(m.box_height(t0), COMPACT_ROW_HEIGHT);

        let t1 = t0 + Duration::from_millis(50);
        let joined = groups_with(&[("me", true)], &[("bob", false)]);
        m.sync(&joined, true, t1, false);
        let mid = t1 + VOICE_TRANSITION / 2;
        assert_eq!(m.pose(&uid("me"), 0., true, mid).y, MEMBER_ROW_STRIDE);
        assert_eq!(
            m.pose(&uid("bob"), 0., false, mid).y,
            2. * MEMBER_ROW_STRIDE
        );
        assert!(m.box_height(mid) > COMPACT_ROW_HEIGHT);
        assert!(m.box_outset(mid) > 0.);
        let settled = t1 + VOICE_TRANSITION + Duration::from_millis(20);
        assert_eq!(
            m.pose(&uid("bob"), 0., false, settled).y,
            2. * MEMBER_ROW_STRIDE
        );

        // Solo leave keeps every row fixed while the purple backdrop tucks back in.
        m.sync(&idle, true, settled, false);
        let mid_leave = settled + VOICE_TRANSITION / 2;
        assert_eq!(
            m.pose(&uid("me"), 0., false, mid_leave).y,
            MEMBER_ROW_STRIDE
        );
        assert_eq!(
            m.pose(&uid("bob"), 0., false, mid_leave).y,
            2. * MEMBER_ROW_STRIDE
        );
    }

    #[test]
    fn peer_joining_empty_voice_keeps_exact_boundary_gap_every_frame() {
        let t0 = Instant::now();
        let mut m = MemberMotion::new(t0);
        let before = groups_with(&[], &[("me", true), ("big", false), ("devon", false)]);
        m.sync(&before, true, t0, false);

        let t1 = t0 + Duration::from_millis(10);
        let after = groups_with(&[("devon", false)], &[("me", true), ("big", false)]);
        m.sync(&after, true, t1, false);
        // Repeat sync mid-flight to verify idempotency.
        for frac in [0.1_f32, 0.35, 0.5, 0.75, 0.95, 1.0] {
            let at = t1 + VOICE_TRANSITION.mul_f32(frac);
            m.sync(&after, true, at, false);
            let box_bottom = m.box_height(at) + VOICE_BOX_OUTSET * m.box_outset(at);
            let me_y = m.pose(&uid("me"), 0., false, at).y;
            let expected_gap = MEMBER_ROW_GAP - VOICE_BOX_OUTSET * m.box_outset(at);
            assert!(
                (me_y - box_bottom - expected_gap).abs() < 0.05,
                "gap drifted at frac={frac}: me_y={me_y}, box_bottom={box_bottom}"
            );
        }
    }

    #[test]
    fn long_jump_uses_clamped_portal_and_interrupts_smoothly() {
        let t0 = Instant::now();
        let mut m = MemberMotion::new(t0);
        let before = groups_with(
            &[("devon", false)],
            &[
                ("me", true),
                ("a", false),
                ("b", false),
                ("c", false),
                ("sasha", false),
            ],
        );
        m.sync(&before, true, t0, false);

        let t1 = t0 + Duration::from_millis(10);
        let after = groups_with(
            &[("devon", false), ("sasha", false)],
            &[("me", true), ("a", false), ("b", false), ("c", false)],
        );
        m.sync(&after, true, t1, false);

        // During lift-off (25% progress), sasha fades out near its starting slot rather than
        // flying straight across the middle of the list.
        let early = t1 + VOICE_TRANSITION.mul_f32(0.25);
        let early_pose = m.pose(&uid("sasha"), 0., true, early);
        assert!(early_pose.opacity < 0.5, "fading out: {early_pose:?}");
        assert!(
            (early_pose.y - 6. * MEMBER_ROW_STRIDE).abs() < PORTAL_TRAVEL,
            "clamped near start: {early_pose:?}"
        );

        // Interrupt mid-flight back to before: no snap on the first frame of reversal.
        m.sync(&before, true, early, false);
        let reversed = m.pose(&uid("sasha"), 0., false, early);
        assert!((reversed.y - early_pose.y).abs() < 0.5);
    }

    #[test]
    fn reduce_motion_snaps_without_scheduling_animation() {
        let t0 = Instant::now();
        let mut m = MemberMotion::new(t0);
        let before = groups_with(&[], &[("me", true), ("bob", false)]);
        m.sync(&before, true, t0, true);
        let after = groups_with(&[("bob", false)], &[("me", true)]);
        m.sync(&after, true, t0 + Duration::from_millis(10), true);
        assert!(!m.is_animating(t0 + Duration::from_millis(10)));
        assert_eq!(
            m.box_height(t0 + Duration::from_millis(10)),
            2. * COMPACT_ROW_HEIGHT + MEMBER_ROW_GAP
        );
    }
}
