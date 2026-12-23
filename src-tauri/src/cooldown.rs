use crate::config::{cooldown_state_path, write_private_json};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;

const MANUAL_MIN_GAP_SECS: i64 = 15;
const DESYNC_MIN_SECS: u64 = 60;
const DESYNC_MAX_SECS: u64 = 180;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncFrequencyProfile {
    /// Default: 5-15m centered long-tail (4-7m 20%, 7-16m 55%, 16-28m 20%, 28-45m 5%)
    Frequent,
    /// Moderate: 10-30m centered long-tail (8-14m 20%, 14-32m 55%, 32-55m 20%, 55-85m 5%)
    Balanced,
    /// Conservative: 30-90m centered long-tail (25-40m 20%, 40-95m 55%, 95-135m 20%, 135-165m 5%)
    Conservative,
}

impl SyncFrequencyProfile {
    pub fn from_str_or_default(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "balanced" => Self::Balanced,
            "conservative" => Self::Conservative,
            _ => Self::Frequent,
        }
    }

    pub fn max_cooldown_secs(self) -> u64 {
        match self {
            Self::Frequent => 45 * 60,
            Self::Balanced => 85 * 60,
            Self::Conservative => 165 * 60,
        }
    }

    pub fn adaptive_backoff_cap_secs(self) -> u64 {
        match self {
            Self::Frequent => 45 * 60,
            Self::Balanced => 85 * 60,
            Self::Conservative => 180 * 60,
        }
    }

    fn regimes_secs(self) -> [(u64, u64); 4] {
        match self {
            Self::Frequent => [
                (4 * 60, 7 * 60),
                (7 * 60, 16 * 60),
                (16 * 60, 28 * 60),
                (28 * 60, 45 * 60),
            ],
            Self::Balanced => [
                (8 * 60, 14 * 60),
                (14 * 60, 32 * 60),
                (32 * 60, 55 * 60),
                (55 * 60, 85 * 60),
            ],
            Self::Conservative => [
                (25 * 60, 40 * 60),
                (40 * 60, 95 * 60),
                (95 * 60, 135 * 60),
                (135 * 60, 165 * 60),
            ],
        }
    }

    fn defer_range_secs(self) -> (u64, u64) {
        match self {
            Self::Frequent => (60, 300),        // 1m - 5m
            Self::Balanced => (120, 480),       // 2m - 8m
            Self::Conservative => (300, 1080),  // 5m - 18m
        }
    }

    fn clamp_retarget_range_secs(self) -> (u64, u64) {
        match self {
            Self::Frequent => (2 * 60, 14 * 60),
            Self::Balanced => (5 * 60, 26 * 60),
            Self::Conservative => (15 * 60, 75 * 60),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OrganicDecision {
    /// 15% natural hesitation deferral without touching remote/CLI.
    Defer { defer_secs: u64 },
    /// Proceed after right-skewed human reaction jitter (4..=32s, mostly 6..=16s)
    /// and schedule a non-quantized multi-regime long-tail cooldown.
    Execute {
        jitter_secs: u64,
        cooldown_secs: u64,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GateOutcome {
    Allowed {
        jitter_secs: u64,
        next_allowed_unix: i64,
        cooldown_secs: u64,
    },
    InFlight,
    CoolingDown {
        remaining_secs: u64,
    },
    Deferred {
        defer_secs: u64,
    },
    Desynced {
        wait_secs: u64,
    },
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct PersistedCooldownState {
    #[serde(default)]
    next_allowed_unix: HashMap<String, i64>,
    #[serde(default)]
    last_manual_unix: HashMap<String, i64>,
    #[serde(default)]
    last_cooldown_secs: HashMap<String, u64>,
    #[serde(default)]
    unchanged_streak: HashMap<String, u32>,
    #[serde(default)]
    last_global_sync_unix: i64,
    #[serde(default)]
    last_global_provider: Option<String>,
}

fn fill_csprng(buf: &mut [u8]) {
    if getrandom::fill(buf).is_err() {
        let mut seed = chrono::Utc::now().timestamp_nanos_opt().unwrap_or(1) as u64;
        for chunk in buf.chunks_mut(8) {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let bytes = seed.to_le_bytes();
            let n = chunk.len();
            chunk.copy_from_slice(&bytes[..n]);
        }
    }
}

fn u16_unit(lo: u8, hi: u8) -> f64 {
    u16::from_le_bytes([lo, hi]) as f64 / 65535.0
}

/// Pure CSPRNG-backed multi-regime long-tail organic cooldown calculator.
///
/// Distribution:
/// - 15% probability: natural hesitation deferral (1-5m for Frequent, etc.)
/// - Remaining 85% across 4 regimes:
///   - 20% short check (bell curve)
///   - 55% typical check (right-skewed bell / log-normal-like, dense around center-low)
///   - 20% focused-work mid-gap (bell curve)
///   - 5% long tail (bell curve)
/// - Always mixes a non-quantized sub-minute offset (0..=59s) so intervals never align to :00.
/// - Human reaction jitter: 4..=32s right-skewed distribution (dense around 6..=16s).
pub fn compute_organic_decision_from_bytes(
    profile: SyncFrequencyProfile,
    bytes: [u8; 16],
) -> OrganicDecision {
    let defer_roll = u16::from_le_bytes([bytes[0], bytes[1]]) % 100;
    let regime_roll = u16::from_le_bytes([bytes[2], bytes[3]]) % 100;
    let u1 = u16_unit(bytes[4], bytes[5]);
    let u2 = u16_unit(bytes[6], bytes[7]);
    let u3 = u16_unit(bytes[8], bytes[9]);
    let uj1 = u16_unit(bytes[10], bytes[11]);
    let uj2 = u16_unit(bytes[12], bytes[13]);
    let sub_sec = (u16::from_le_bytes([bytes[14], bytes[15]]) % 60) as u64;

    if defer_roll < 15 {
        let (d_min, d_max) = profile.defer_range_secs();
        let bell = (u1 + u2 + u3) / 3.0;
        let base = d_min + ((d_max - d_min) as f64 * bell).round() as u64;
        let non_quant = ((base / 60) * 60 + sub_sec).clamp(d_min, d_max);
        return OrganicDecision::Defer {
            defer_secs: non_quant,
        };
    }

    let regimes = profile.regimes_secs();
    let bell = (u1 + u2 + u3) / 3.0;
    let (r_min, r_max, shape) = if regime_roll < 20 {
        (regimes[0].0, regimes[0].1, bell)
    } else if regime_roll < 75 {
        // Log-normal-like right-skewed curve: denser around 9-13m in the 7-16m band
        let skewed = (0.65 * bell + 0.35 * (u1 * u2)).clamp(0.0, 1.0);
        (regimes[1].0, regimes[1].1, skewed)
    } else if regime_roll < 95 {
        (regimes[2].0, regimes[2].1, bell)
    } else {
        (regimes[3].0, regimes[3].1, bell)
    };

    let raw_secs = r_min + ((r_max - r_min) as f64 * shape).round() as u64;
    // Inject non-quantized seconds (0..=59) while staying cleanly within regime bounds
    let cooldown_secs = ((raw_secs / 60) * 60 + sub_sec).clamp(r_min, r_max);

    // Right-skewed human reaction jitter: 4..=32s, dense around 6..=16s
    let jitter_shape = (0.70 * uj1.powf(2.1) + 0.30 * ((uj1 + uj2) * 0.5)).clamp(0.0, 1.0);
    let jitter_secs = (4.0 + (jitter_shape * 28.0).round()) as u64;

    OrganicDecision::Execute {
        jitter_secs: jitter_secs.clamp(4, 32),
        cooldown_secs,
    }
}

pub fn sample_organic_decision(profile: SyncFrequencyProfile) -> OrganicDecision {
    let mut bytes = [0u8; 16];
    fill_csprng(&mut bytes);
    compute_organic_decision_from_bytes(profile, bytes)
}

/// Anti-periodicity guard: returns true if `candidate` is within +/-15% of `previous`.
pub fn is_too_close_to_previous(candidate_secs: u64, previous_secs: u64) -> bool {
    if previous_secs == 0 {
        return false;
    }
    let diff = candidate_secs.abs_diff(previous_secs);
    diff * 100 <= previous_secs * 15
}

/// Picks `retry_secs` once when `candidate_secs` falls within +/-15% of `previous_secs`.
pub fn apply_anti_periodicity(
    candidate_secs: u64,
    previous_secs: Option<u64>,
    retry_secs: u64,
) -> u64 {
    match previous_secs {
        Some(prev) if is_too_close_to_previous(candidate_secs, prev) => retry_secs,
        _ => candidate_secs,
    }
}

/// Computes the adaptive backoff multiplier when consecutive snapshots have unchanged usage.
/// - streak < 2: 1.0x (normal frequency)
/// - streak >= 2: scales smoothly by random 1.3..=1.6 per step above 1, capped by profile ceiling.
pub fn apply_adaptive_backoff_secs(
    base_secs: u64,
    unchanged_streak: u32,
    profile: SyncFrequencyProfile,
    factor_unit: f64,
) -> u64 {
    if unchanged_streak < 2 {
        return base_secs;
    }
    let step_factor = 1.3 + factor_unit.clamp(0.0, 1.0) * 0.3; // 1.3 ..= 1.6
    let exponent = (unchanged_streak - 1).min(4) as i32;
    let scaled = (base_secs as f64 * step_factor.powi(exponent)).round() as u64;
    scaled.min(profile.adaptive_backoff_cap_secs())
}

pub fn sample_desync_gap_secs() -> u64 {
    let mut bytes = [0u8; 2];
    fill_csprng(&mut bytes);
    let span = DESYNC_MAX_SECS - DESYNC_MIN_SECS + 1;
    DESYNC_MIN_SECS + (u16::from_le_bytes(bytes) as u64 % span)
}

fn sample_unit_f64() -> f64 {
    let mut bytes = [0u8; 2];
    fill_csprng(&mut bytes);
    u16_unit(bytes[0], bytes[1])
}

pub struct CooldownManager {
    state_path: Option<PathBuf>,
    state: Mutex<PersistedCooldownState>,
    in_flight: Mutex<HashSet<String>>,
}

impl CooldownManager {
    pub fn load_default() -> Self {
        let path = cooldown_state_path();
        let persisted = fs::read_to_string(&path)
            .ok()
            .and_then(|raw| serde_json::from_str::<PersistedCooldownState>(&raw).ok())
            .unwrap_or_default();
        Self {
            state_path: Some(path),
            state: Mutex::new(persisted),
            in_flight: Mutex::new(HashSet::new()),
        }
    }

    #[cfg(test)]
    pub fn in_memory() -> Self {
        Self {
            state_path: None,
            state: Mutex::new(PersistedCooldownState::default()),
            in_flight: Mutex::new(HashSet::new()),
        }
    }

    /// Re-clamps any persisted `next_allowed_unix` that exceeds the active profile ceiling
    /// (for example after switching from Conservative 90-140m to Frequent 5-15m).
    pub fn clamp_to_profile(&self, profile: SyncFrequencyProfile, now_unix: i64) -> usize {
        let Ok(mut st) = self.state.lock() else {
            return 0;
        };
        let ceiling = profile.max_cooldown_secs() as i64;
        let (re_min, re_max) = profile.clamp_retarget_range_secs();
        let mut adjusted = 0usize;

        for next_at in st.next_allowed_unix.values_mut() {
            if *next_at - now_unix > ceiling {
                let mut bytes = [0u8; 4];
                fill_csprng(&mut bytes);
                let u = u16_unit(bytes[0], bytes[1]);
                let sub = (u16::from_le_bytes([bytes[2], bytes[3]]) % 60) as u64;
                let base = re_min + ((re_max - re_min) as f64 * u).round() as u64;
                let secs = ((base / 60) * 60 + sub).clamp(re_min, re_max);
                *next_at = now_unix + secs as i64;
                adjusted += 1;
            }
        }

        if adjusted > 0 {
            self.persist_locked(&st);
        }
        adjusted
    }

    /// Evaluates whether a passive background trigger is permitted to run, applying:
    /// - single-flight in-flight guard
    /// - per-provider cooldown check
    /// - cross-provider desync stagger (60..=180s after a different provider synced)
    /// - 15% natural deferral
    /// - anti-periodicity (+/-15% re-roll)
    /// - adaptive backoff when consecutive snapshots were unchanged
    pub fn try_acquire_passive_with_profile(
        &self,
        provider_id: &str,
        now_unix: i64,
        profile: SyncFrequencyProfile,
        decision: OrganicDecision,
        retry_decision: Option<OrganicDecision>,
        desync_gap_secs: u64,
    ) -> GateOutcome {
        let mut inflight = match self.in_flight.lock() {
            Ok(g) => g,
            Err(_) => return GateOutcome::InFlight,
        };
        if inflight.contains(provider_id) {
            return GateOutcome::InFlight;
        }

        let mut st = match self.state.lock() {
            Ok(g) => g,
            Err(_) => return GateOutcome::InFlight,
        };

        let next_at = *st.next_allowed_unix.get(provider_id).unwrap_or(&0);
        if now_unix < next_at {
            return GateOutcome::CoolingDown {
                remaining_secs: (next_at - now_unix).max(1) as u64,
            };
        }

        // Cross-provider desync: stagger if a different provider synced very recently
        if let Some(ref last_pid) = st.last_global_provider {
            if last_pid != provider_id && st.last_global_sync_unix > 0 {
                let desync_until = st.last_global_sync_unix + desync_gap_secs as i64;
                if now_unix < desync_until {
                    let wait_secs = (desync_until - now_unix).max(1) as u64;
                    st.next_allowed_unix
                        .insert(provider_id.to_string(), desync_until);
                    self.persist_locked(&st);
                    return GateOutcome::Desynced { wait_secs };
                }
            }
        }

        match decision {
            OrganicDecision::Defer { defer_secs } => {
                st.next_allowed_unix
                    .insert(provider_id.to_string(), now_unix + defer_secs as i64);
                self.persist_locked(&st);
                GateOutcome::Deferred { defer_secs }
            }
            OrganicDecision::Execute {
                jitter_secs,
                cooldown_secs,
            } => {
                let prev = st.last_cooldown_secs.get(provider_id).copied();
                let retry_cd = match retry_decision {
                    Some(OrganicDecision::Execute {
                        cooldown_secs: rc, ..
                    }) => rc,
                    _ => cooldown_secs,
                };
                let anti_periodic = apply_anti_periodicity(cooldown_secs, prev, retry_cd);
                let streak = *st.unchanged_streak.get(provider_id).unwrap_or(&0);
                let final_cooldown =
                    apply_adaptive_backoff_secs(anti_periodic, streak, profile, sample_unit_f64());

                let next_allowed_unix = now_unix + final_cooldown as i64;
                st.next_allowed_unix
                    .insert(provider_id.to_string(), next_allowed_unix);
                st.last_cooldown_secs
                    .insert(provider_id.to_string(), final_cooldown);
                st.last_global_sync_unix = now_unix;
                st.last_global_provider = Some(provider_id.to_string());
                self.persist_locked(&st);
                inflight.insert(provider_id.to_string());
                GateOutcome::Allowed {
                    jitter_secs,
                    next_allowed_unix,
                    cooldown_secs: final_cooldown,
                }
            }
        }
    }

    /// Convenience wrapper that samples fresh CSPRNG decisions and desync gap.
    pub fn try_acquire_passive(
        &self,
        provider_id: &str,
        now_unix: i64,
        profile: SyncFrequencyProfile,
    ) -> GateOutcome {
        let decision = sample_organic_decision(profile);
        let retry = sample_organic_decision(profile);
        let desync = sample_desync_gap_secs();
        self.try_acquire_passive_with_profile(
            provider_id,
            now_unix,
            profile,
            decision,
            Some(retry),
            desync,
        )
    }

    /// Records whether the latest synced snapshot had usage changes.
    /// - Changed: resets unchanged streak to 0 immediately (returns to normal frequency).
    /// - Unchanged: increments streak; once >= 2, gently extends next_allowed_unix by 1.3..=1.6x
    ///   (up to the profile cap).
    pub fn record_snapshot_delta(
        &self,
        provider_id: &str,
        changed: bool,
        profile: SyncFrequencyProfile,
        now_unix: i64,
    ) -> Option<i64> {
        let mut st = self.state.lock().ok()?;
        if changed {
            st.unchanged_streak.insert(provider_id.to_string(), 0);
            self.persist_locked(&st);
            return st.next_allowed_unix.get(provider_id).copied();
        }

        let next_streak = st
            .unchanged_streak
            .get(provider_id)
            .copied()
            .unwrap_or(0)
            .saturating_add(1);
        st.unchanged_streak
            .insert(provider_id.to_string(), next_streak);

        if next_streak >= 2 {
            if let Some(cur_next) = st.next_allowed_unix.get(provider_id).copied() {
                if cur_next > now_unix {
                    let rem = (cur_next - now_unix) as u64;
                    let factor = 1.3 + sample_unit_f64() * 0.3; // 1.3..=1.6
                    let extended = ((rem as f64 * factor).round() as u64)
                        .min(profile.adaptive_backoff_cap_secs());
                    let new_next = now_unix + extended as i64;
                    st.next_allowed_unix
                        .insert(provider_id.to_string(), new_next);
                    self.persist_locked(&st);
                    return Some(new_next);
                }
            }
        }

        self.persist_locked(&st);
        st.next_allowed_unix.get(provider_id).copied()
    }

    /// Evaluates whether an explicit user-triggered refresh is allowed.
    pub fn try_acquire_manual(
        &self,
        provider_id: &str,
        now_unix: i64,
        profile: SyncFrequencyProfile,
    ) -> GateOutcome {
        let mut inflight = match self.in_flight.lock() {
            Ok(g) => g,
            Err(_) => return GateOutcome::InFlight,
        };
        if inflight.contains(provider_id) {
            return GateOutcome::InFlight;
        }

        let mut st = match self.state.lock() {
            Ok(g) => g,
            Err(_) => return GateOutcome::InFlight,
        };

        let last_manual = *st.last_manual_unix.get(provider_id).unwrap_or(&0);
        if now_unix - last_manual < MANUAL_MIN_GAP_SECS {
            let remaining = (MANUAL_MIN_GAP_SECS - (now_unix - last_manual)).max(1) as u64;
            return GateOutcome::CoolingDown {
                remaining_secs: remaining,
            };
        }

        st.last_manual_unix
            .insert(provider_id.to_string(), now_unix);
        let decision = sample_organic_decision(profile);
        let cooldown_secs = match decision {
            OrganicDecision::Defer { defer_secs } => defer_secs + 300,
            OrganicDecision::Execute { cooldown_secs, .. } => cooldown_secs,
        };
        let next_passive = now_unix + cooldown_secs as i64;
        st.next_allowed_unix
            .insert(provider_id.to_string(), next_passive);
        st.last_cooldown_secs
            .insert(provider_id.to_string(), cooldown_secs);
        self.persist_locked(&st);
        inflight.insert(provider_id.to_string());
        GateOutcome::Allowed {
            jitter_secs: 0,
            next_allowed_unix: next_passive,
            cooldown_secs,
        }
    }

    pub fn release(&self, provider_id: &str) {
        if let Ok(mut inflight) = self.in_flight.lock() {
            inflight.remove(provider_id);
        }
    }

    pub fn next_allowed_unix(&self, provider_id: &str) -> Option<i64> {
        let guard = self.state.lock().ok()?;
        let ts = *guard.next_allowed_unix.get(provider_id)?;
        if ts > 0 {
            Some(ts)
        } else {
            None
        }
    }

    #[cfg(test)]
    pub fn unchanged_streak(&self, provider_id: &str) -> u32 {
        self.state
            .lock()
            .ok()
            .and_then(|g| g.unchanged_streak.get(provider_id).copied())
            .unwrap_or(0)
    }

    /// Short randomized backoff when a silent background sync fails or times out.
    pub fn set_short_backoff(
        &self,
        provider_id: &str,
        now_unix: i64,
        min_secs: u64,
        max_secs: u64,
    ) -> i64 {
        let mut bytes = [0u8; 2];
        fill_csprng(&mut bytes);
        let span = max_secs.saturating_sub(min_secs).max(1);
        let offset = (u16::from_le_bytes(bytes) as u64) % span;
        let next_at = now_unix + (min_secs + offset) as i64;
        if let Ok(mut st) = self.state.lock() {
            st.next_allowed_unix
                .insert(provider_id.to_string(), next_at);
            self.persist_locked(&st);
        }
        next_at
    }

    #[cfg(test)]
    fn force_next_allowed_unix(&self, provider_id: &str, ts: i64) {
        if let Ok(mut st) = self.state.lock() {
            st.next_allowed_unix.insert(provider_id.to_string(), ts);
        }
    }

    fn persist_locked(&self, st: &PersistedCooldownState) {
        if let Some(path) = &self.state_path {
            let _ = write_private_json(path, st);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes_with(defer_roll: u16, regime_roll: u16, u: u16, sub_sec: u16) -> [u8; 16] {
        let d = defer_roll.to_le_bytes();
        let r = regime_roll.to_le_bytes();
        let uv = u.to_le_bytes();
        let s = sub_sec.to_le_bytes();
        [
            d[0], d[1], r[0], r[1], uv[0], uv[1], uv[0], uv[1], uv[0], uv[1], uv[0], uv[1],
            uv[0], uv[1], s[0], s[1],
        ]
    }

    #[test]
    fn frequent_profile_regimes_defer_and_jitter_bounds() {
        let p = SyncFrequencyProfile::Frequent;

        // 15% natural deferral: 1..=5m
        let defer = compute_organic_decision_from_bytes(p, bytes_with(5, 50, 32768, 23));
        match defer {
            OrganicDecision::Defer { defer_secs } => {
                assert!((60..=300).contains(&defer_secs));
                assert_eq!(defer_secs % 60, 23);
            }
            _ => panic!("expected defer"),
        }

        // 20% short: 4..=7m
        let short = compute_organic_decision_from_bytes(p, bytes_with(50, 10, 32768, 17));
        match short {
            OrganicDecision::Execute {
                jitter_secs,
                cooldown_secs,
            } => {
                assert!((4..=32).contains(&jitter_secs));
                assert!((240..=420).contains(&cooldown_secs));
                assert_eq!(cooldown_secs % 60, 17);
            }
            _ => panic!("expected short execute"),
        }

        // 55% normal: 7..=16m
        let normal = compute_organic_decision_from_bytes(p, bytes_with(50, 40, 32768, 41));
        match normal {
            OrganicDecision::Execute {
                jitter_secs,
                cooldown_secs,
            } => {
                assert!((4..=32).contains(&jitter_secs));
                assert!((420..=960).contains(&cooldown_secs));
                assert_eq!(cooldown_secs % 60, 41);
            }
            _ => panic!("expected normal execute"),
        }

        // 20% mid-gap: 16..=28m
        let mid = compute_organic_decision_from_bytes(p, bytes_with(50, 85, 32768, 9));
        match mid {
            OrganicDecision::Execute { cooldown_secs, .. } => {
                assert!((960..=1680).contains(&cooldown_secs));
            }
            _ => panic!("expected mid execute"),
        }

        // 5% long tail: 28..=45m
        let tail = compute_organic_decision_from_bytes(p, bytes_with(50, 98, 32768, 53));
        match tail {
            OrganicDecision::Execute { cooldown_secs, .. } => {
                assert!((1680..=2700).contains(&cooldown_secs));
            }
            _ => panic!("expected long-tail execute"),
        }
    }

    #[test]
    fn balanced_and_conservative_profiles_stay_within_bounds() {
        for (profile, min_s, max_s) in [
            (SyncFrequencyProfile::Balanced, 8 * 60, 85 * 60),
            (SyncFrequencyProfile::Conservative, 25 * 60, 165 * 60),
        ] {
            for regime in [5u16, 45, 85, 97] {
                let d = compute_organic_decision_from_bytes(profile, bytes_with(50, regime, 30000, 31));
                match d {
                    OrganicDecision::Execute {
                        jitter_secs,
                        cooldown_secs,
                    } => {
                        assert!((4..=32).contains(&jitter_secs));
                        assert!((min_s..=max_s).contains(&cooldown_secs));
                    }
                    _ => panic!("expected execute"),
                }
            }
        }
    }

    #[test]
    fn anti_periodicity_guard_rerolls_within_15_percent() {
        assert!(is_too_close_to_previous(660, 600)); // +10%
        assert!(is_too_close_to_previous(520, 600)); // -13.3%
        assert!(!is_too_close_to_previous(750, 600)); // +25%

        let rerolled = apply_anti_periodicity(630, Some(600), 910);
        assert_eq!(rerolled, 910);

        let kept = apply_anti_periodicity(820, Some(600), 910);
        assert_eq!(kept, 820);
    }

    #[test]
    fn cross_provider_desync_staggers_concurrent_wakeups() {
        let mgr = CooldownManager::in_memory();
        let now = 1_700_000_000;

        let g1 = mgr.try_acquire_passive_with_profile(
            "gemini",
            now,
            SyncFrequencyProfile::Frequent,
            OrganicDecision::Execute {
                jitter_secs: 10,
                cooldown_secs: 600,
            },
            None,
            120,
        );
        assert!(matches!(g1, GateOutcome::Allowed { .. }));

        // Different provider trying 15s later must be staggered by remaining desync gap (105s)
        let m1 = mgr.try_acquire_passive_with_profile(
            "muse",
            now + 15,
            SyncFrequencyProfile::Frequent,
            OrganicDecision::Execute {
                jitter_secs: 8,
                cooldown_secs: 700,
            },
            None,
            120,
        );
        assert_eq!(m1, GateOutcome::Desynced { wait_secs: 105 });

        // After desync window passes (now + 125), muse is allowed
        let m2 = mgr.try_acquire_passive_with_profile(
            "muse",
            now + 125,
            SyncFrequencyProfile::Frequent,
            OrganicDecision::Execute {
                jitter_secs: 8,
                cooldown_secs: 700,
            },
            None,
            120,
        );
        assert!(matches!(m2, GateOutcome::Allowed { .. }));
        mgr.release("gemini");
        mgr.release("muse");
    }

    #[test]
    fn adaptive_backoff_extends_on_unchanged_streak_and_resets_on_change() {
        let p = SyncFrequencyProfile::Frequent;
        assert_eq!(apply_adaptive_backoff_secs(600, 0, p, 0.5), 600);
        assert_eq!(apply_adaptive_backoff_secs(600, 1, p, 0.5), 600);
        // streak 2 with factor 1.45 -> 870s
        assert_eq!(apply_adaptive_backoff_secs(600, 2, p, 0.5), 870);
        // Caps cleanly at profile ceiling (2700s)
        assert_eq!(apply_adaptive_backoff_secs(2000, 5, p, 1.0), 2700);

        let mgr = CooldownManager::in_memory();
        let now = 1_700_000_000;
        mgr.force_next_allowed_unix("gemini", now + 600);

        // 1st unchanged: streak becomes 1, no extension yet
        let n1 = mgr.record_snapshot_delta("gemini", false, p, now).unwrap();
        assert_eq!(mgr.unchanged_streak("gemini"), 1);
        assert_eq!(n1, now + 600);

        // 2nd unchanged: streak becomes 2, next_allowed_unix extended by 1.3..=1.6x
        let n2 = mgr.record_snapshot_delta("gemini", false, p, now).unwrap();
        assert_eq!(mgr.unchanged_streak("gemini"), 2);
        assert!(n2 >= now + 780 && n2 <= now + 960);

        // Usage changed -> streak resets to 0 immediately
        let _ = mgr.record_snapshot_delta("gemini", true, p, now + 10);
        assert_eq!(mgr.unchanged_streak("gemini"), 0);
    }

    #[test]
    fn clamp_to_profile_shrinks_legacy_long_cooldowns() {
        let mgr = CooldownManager::in_memory();
        let now = 1_700_000_000;
        // Legacy conservative cooldown: 120 minutes remaining
        mgr.force_next_allowed_unix("antigravity", now + 120 * 60);
        mgr.force_next_allowed_unix("gemini", now + 10 * 60);

        let adjusted = mgr.clamp_to_profile(SyncFrequencyProfile::Frequent, now);
        assert_eq!(adjusted, 1);

        let ag_next = mgr.next_allowed_unix("antigravity").unwrap();
        let ag_rem = ag_next - now;
        assert!((120..=14 * 60).contains(&ag_rem));

        // Gemini was already within Frequent range -> untouched
        assert_eq!(mgr.next_allowed_unix("gemini").unwrap(), now + 10 * 60);
    }

    #[test]
    fn manual_gate_guards_rapid_bursts() {
        let mgr = CooldownManager::in_memory();
        let now = 1_700_000_000;

        let first = mgr.try_acquire_manual("antigravity", now, SyncFrequencyProfile::Frequent);
        assert!(matches!(first, GateOutcome::Allowed { jitter_secs: 0, .. }));
        mgr.release("antigravity");

        let too_soon =
            mgr.try_acquire_manual("antigravity", now + 5, SyncFrequencyProfile::Frequent);
        assert_eq!(too_soon, GateOutcome::CoolingDown { remaining_secs: 10 });

        let ok_again =
            mgr.try_acquire_manual("antigravity", now + 16, SyncFrequencyProfile::Frequent);
        assert!(matches!(
            ok_again,
            GateOutcome::Allowed { jitter_secs: 0, .. }
        ));
    }
}
