use crate::providers::QuotaMetric;
use chrono::{DateTime, Datelike, FixedOffset, Local, NaiveDate, NaiveDateTime, TimeZone, Utc};
use regex::Regex;
use serde_json::Value;

/// Converts a remaining percentage (0..100) into a normalized used percentage (0..100).
pub fn remaining_to_used_pct(remaining_pct: f64) -> f64 {
    if !remaining_pct.is_finite() {
        return 0.0;
    }
    (100.0 - remaining_pct).clamp(0.0, 100.0)
}

/// Clamps a used percentage to 0..100.
pub fn normalize_used_pct(used_pct: f64) -> f64 {
    if !used_pct.is_finite() {
        return 0.0;
    }
    used_pct.clamp(0.0, 100.0)
}

/// Checks whether an RFC 3339 timestamp is older than `threshold_hours` hours.
pub fn is_timestamp_stale(iso: &str, now_utc: DateTime<Utc>, threshold_hours: i64) -> bool {
    let Ok(parsed) = DateTime::parse_from_rfc3339(iso) else {
        return false;
    };
    let age_secs = now_utc
        .signed_duration_since(parsed.with_timezone(&Utc))
        .num_seconds();
    age_secs >= threshold_hours.max(1) * 3600
}

pub fn local_fixed_offset() -> FixedOffset {
    *Local::now().offset()
}

/// Formats remaining time until `reset_at` in ultra-compact fixed-width form using an explicit offset:
/// - `<= 0s`  -> `now`
/// - `< 1h`   -> `45m`
/// - `< 24h`  -> `4h12m` / `23h59m`
/// - `>= 24h` -> `12/28` (M/D in the target offset)
pub fn format_short_reset_with_offset(
    reset_at: DateTime<Utc>,
    now_utc: DateTime<Utc>,
    offset: FixedOffset,
) -> String {
    let diff = reset_at.signed_duration_since(now_utc).num_seconds();
    if diff <= 0 {
        return "now".to_string();
    }
    if diff >= 86_400 {
        let local_dt = reset_at.with_timezone(&offset);
        return format!("{}/{}", local_dt.month(), local_dt.day());
    }
    let hours = diff / 3600;
    let mins = (diff % 3600) / 60;
    if hours > 0 {
        format!("{}h{:02}m", hours, mins)
    } else {
        format!("{}m", mins.max(1))
    }
}

pub fn format_short_reset(reset_at: DateTime<Utc>, now_utc: DateTime<Utc>) -> String {
    format_short_reset_with_offset(reset_at, now_utc, local_fixed_offset())
}

fn tz_abbrev_to_offset_secs(abbrev: &str) -> i32 {
    match abbrev.to_ascii_uppercase().as_str() {
        "JST" | "KST" => 9 * 3600,
        "UTC" | "GMT" => 0,
        "PST" => -8 * 3600,
        "PDT" => -7 * 3600,
        "EST" => -5 * 3600,
        "EDT" => -4 * 3600,
        "CST" => -6 * 3600,
        "CDT" => -5 * 3600,
        "CET" => 3600,
        "CEST" => 2 * 3600,
        _ => Local::now().offset().local_minus_utc(),
    }
}

fn parse_antigravity_row(
    text: &str,
    row_pattern: &str,
    is_remaining: bool,
    now_utc: DateTime<Utc>,
    offset: FixedOffset,
) -> Option<(f64, Option<String>, String)> {
    let to_used = |val: f64| {
        if is_remaining {
            remaining_to_used_pct(val)
        } else {
            normalize_used_pct(val)
        }
    };

    // Pattern 1: ISO-8601 timestamp
    let re_iso = Regex::new(&format!(
        r"(?i){}\s+(\d{{1,3}}(?:\.\d+)?)%\s+(\d{{4}}-\d{{2}}-\d{{2}}T\d{{2}}:\d{{2}}:\d{{2}}(?:\.\d+)?(?:Z|[+-]\d{{2}}:\d{{2}}))",
        row_pattern
    ))
    .ok()?;
    if let Some(cap) = re_iso.captures(text) {
        let raw_pct: f64 = cap.get(1)?.as_str().parse().ok()?;
        let iso = cap.get(2)?.as_str();
        let used = to_used(raw_pct);
        if iso.starts_with("1970-") {
            return Some((used, None, "--".to_string()));
        }
        if let Ok(dt) = DateTime::parse_from_rfc3339(iso) {
            let utc = dt.with_timezone(&Utc);
            return Some((
                used,
                Some(utc.to_rfc3339()),
                format_short_reset_with_offset(utc, now_utc, offset),
            ));
        }
    }

    // Pattern 2: YYYY-MM-DD HH:MM [TZ]
    let re_dt = Regex::new(&format!(
        r"(?i){}\s+(\d{{1,3}}(?:\.\d+)?)%\s+(\d{{4}}-\d{{2}}-\d{{2}})\s+(\d{{2}}:\d{{2}})(?:\s+([A-Z]{{2,5}}))?",
        row_pattern
    ))
    .ok()?;
    if let Some(cap) = re_dt.captures(text) {
        let raw_pct: f64 = cap.get(1)?.as_str().parse().ok()?;
        let date_s = cap.get(2)?.as_str();
        let time_s = cap.get(3)?.as_str();
        let tz = cap.get(4).map(|m| m.as_str()).unwrap_or("");
        let used = to_used(raw_pct);
        if date_s.starts_with("1970-") {
            return Some((used, None, "--".to_string()));
        }
        if let Ok(naive) = NaiveDateTime::parse_from_str(
            &format!("{} {}:00", date_s, time_s),
            "%Y-%m-%d %H:%M:%S",
        ) {
            let offset_secs = if tz.is_empty() {
                offset.local_minus_utc()
            } else {
                tz_abbrev_to_offset_secs(tz)
            };
            if let Some(parsed_offset) = FixedOffset::east_opt(offset_secs) {
                if let Some(local_dt) = parsed_offset.from_local_datetime(&naive).single() {
                    let utc = local_dt.with_timezone(&Utc);
                    return Some((
                        used,
                        Some(utc.to_rfc3339()),
                        format_short_reset_with_offset(utc, now_utc, offset),
                    ));
                }
            }
        }
    }

    // Pattern 3: percentage only (unused / no reset timestamp)
    let re_pct = Regex::new(&format!(
        r"(?i){}\s+(\d{{1,3}}(?:\.\d+)?)%",
        row_pattern
    ))
    .ok()?;
    if let Some(cap) = re_pct.captures(text) {
        let raw_pct: f64 = cap.get(1)?.as_str().parse().ok()?;
        let used = to_used(raw_pct);
        return Some((used, None, "--".to_string()));
    }

    None
}

/// Parses relative refresh phrases such as:
/// - "it will fully refresh in 5 days, 5 hours."
/// - "it will fully refresh in 3 hours, 1 minute."
/// - "refreshes in 45 minutes"
pub fn parse_relative_refresh_utc(text: &str, now_utc: DateTime<Utc>) -> Option<DateTime<Utc>> {
    let clause_re = Regex::new(r"(?i)(?:refresh(?:es)?|resets?)\s+in\s+([^.\n]+)").ok()?;
    let clause = clause_re.captures(text)?.get(1)?.as_str();

    let mut total_secs: i64 = 0;
    let unit_re =
        Regex::new(r"(?i)(\d+)\s*(days?|d\b|hours?|hrs?|h\b|minutes?|mins?|m\b)").ok()?;
    for cap in unit_re.captures_iter(clause) {
        let val: i64 = cap.get(1)?.as_str().parse().ok()?;
        let unit = cap.get(2)?.as_str().to_ascii_lowercase();
        if unit.starts_with('d') {
            total_secs += val * 86_400;
        } else if unit.starts_with('h') {
            total_secs += val * 3_600;
        } else if unit.starts_with('m') {
            total_secs += val * 60;
        }
    }
    if total_secs <= 0 {
        return None;
    }
    Some(now_utc + chrono::Duration::seconds(total_secs))
}

fn parse_usage_modal_limit_block(
    section: &str,
    limit_heading_pattern: &str,
    other_heading_pattern: &str,
    now_utc: DateTime<Utc>,
    offset: FixedOffset,
) -> Option<(f64, Option<String>, String)> {
    let head_re = Regex::new(&format!(r"(?i){}", limit_heading_pattern)).ok()?;
    let m = head_re.find(section)?;
    let after = &section[m.end()..];

    let other_re = Regex::new(&format!(r"(?i){}", other_heading_pattern)).ok()?;
    let slice = match other_re.find(after) {
        Some(o) => &after[..o.start()],
        None => after,
    };

    let pct_re = Regex::new(r"(\d{1,3}(?:\.\d+)?)\s*%").ok()?;
    let rem: f64 = pct_re.captures(slice)?.get(1)?.as_str().parse().ok()?;
    let used = remaining_to_used_pct(rem);

    if let Some(reset_utc) = parse_relative_refresh_utc(slice, now_utc) {
        return Some((
            used,
            Some(reset_utc.to_rfc3339()),
            format_short_reset_with_offset(reset_utc, now_utc, offset),
        ));
    }

    // Fallback to ISO-8601 if present inside the block
    let iso_re = Regex::new(
        r"(\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?(?:Z|[+-]\d{2}:\d{2}))",
    )
    .ok()?;
    if let Some(cap) = iso_re.captures(slice) {
        let iso = cap.get(1)?.as_str();
        if !iso.starts_with("1970-") {
            if let Ok(dt) = DateTime::parse_from_rfc3339(iso) {
                let utc = dt.with_timezone(&Utc);
                return Some((
                    used,
                    Some(utc.to_rfc3339()),
                    format_short_reset_with_offset(utc, now_utc, offset),
                ));
            }
        }
    }

    Some((used, None, "--".to_string()))
}

/// Parses the Antigravity Web `Settings -> Usage` modal sectioned layout:
/// - `Gemini Models` -> `Weekly Limit Remaining` / `Five Hour Limit Remaining`
/// - `Claude and GPT models` -> `Weekly Limit Remaining` / `Five Hour Limit Remaining`
fn parse_antigravity_sectioned_modal(
    text: &str,
    now_utc: DateTime<Utc>,
    offset: FixedOffset,
) -> Option<(Vec<QuotaMetric>, usize)> {
    let gem_re = Regex::new(r"(?i)Gemini\s+Models").ok()?;
    let claude_re = Regex::new(r"(?i)Claude\s+and\s+GPT\s+models").ok()?;

    let gem_pos = gem_re.find(text)?;
    let claude_pos = claude_re.find(text);

    let (gem_section, claude_section) = match claude_pos {
        Some(cp) if cp.start() > gem_pos.start() => {
            (&text[gem_pos.end()..cp.start()], Some(&text[cp.end()..]))
        }
        Some(cp) => (&text[gem_pos.end()..], Some(&text[cp.end()..gem_pos.start()])),
        None => (&text[gem_pos.end()..], None),
    };

    let five_pat = r"Five\s+Hour\s+Limit\s+Remaining";
    let week_pat = r"Weekly\s+Limit\s+Remaining";

    let g5 = parse_usage_modal_limit_block(gem_section, five_pat, week_pat, now_utc, offset);
    let g7 = parse_usage_modal_limit_block(gem_section, week_pat, five_pat, now_utc, offset);
    let c5 = claude_section
        .and_then(|s| parse_usage_modal_limit_block(s, five_pat, week_pat, now_utc, offset));
    let c7 = claude_section
        .and_then(|s| parse_usage_modal_limit_block(s, week_pat, five_pat, now_utc, offset));

    let matched_rows = [&g5, &g7, &c5, &c7].iter().filter(|x| x.is_some()).count();
    if matched_rows < 2 {
        return None;
    }

    let make_metric = |id: &str, short: &str, full: &str, v: Option<(f64, Option<String>, String)>| {
        let (used_pct, reset_at, reset_label) = v.unwrap_or((0.0, None, "--".to_string()));
        QuotaMetric {
            id: id.to_string(),
            short_label: short.to_string(),
            full_label: full.to_string(),
            used_pct,
            reset_at,
            reset_label,
        }
    };

    let metrics = vec![
        make_metric("g_5h", "G 5h", "Gemini 5-hour limit", g5),
        make_metric("g_7d", "G 7d", "Gemini weekly limit", g7),
        make_metric("c_5h", "C 5h", "Claude/GPT 5-hour limit", c5),
        make_metric("c_7d", "C 7d", "Claude/GPT weekly limit", c7),
    ];
    Some((metrics, matched_rows))
}

/// Parses Antigravity quota output from CLI (`agy -p "/quota"` / `/usage`) or WebView DOM text.
/// Handles both remaining percentages (`100 - remaining`) and used percentages.
pub fn parse_antigravity_quota_text_with_offset(
    text: &str,
    now_utc: DateTime<Utc>,
    offset: FixedOffset,
) -> Result<Vec<QuotaMetric>, String> {
    if let Some((metrics, _)) = parse_antigravity_sectioned_modal(text, now_utc, offset) {
        return Ok(metrics);
    }

    struct MetricPatternSpec {
        id: &'static str,
        short_label: &'static str,
        full_label: &'static str,
        patterns: &'static [(&'static str, bool)],
    }

    const SPECS: [MetricPatternSpec; 4] = [
        MetricPatternSpec {
            id: "g_5h",
            short_label: "G 5h",
            full_label: "Gemini 5-hour limit",
            patterns: &[
                (r"Gemini Models\s+Five Hour Limit Remaining", true),
                (r"Gemini[^\n]{0,40}?(?:5[\s-]*h(?:our)?|Five Hour|5時間)[^\n]{0,30}?(?:Remaining|残り)", true),
                (r"Gemini[^\n]{0,40}?(?:5[\s-]*h(?:our)?|Five Hour|5時間)[^\n]{0,30}?(?:Used|使用済み|使用中)", false),
            ],
        },
        MetricPatternSpec {
            id: "g_7d",
            short_label: "G 7d",
            full_label: "Gemini weekly limit",
            patterns: &[
                (r"Gemini Models\s+Weekly Limit Remaining", true),
                (r"Gemini[^\n]{0,40}?(?:Weekly|7[\s-]*d(?:ay)?|週間)[^\n]{0,30}?(?:Remaining|残り)", true),
                (r"Gemini[^\n]{0,40}?(?:Weekly|7[\s-]*d(?:ay)?|週間)[^\n]{0,30}?(?:Used|使用済み|使用中)", false),
            ],
        },
        MetricPatternSpec {
            id: "c_5h",
            short_label: "C 5h",
            full_label: "Claude/GPT 5-hour limit",
            patterns: &[
                (r"Claude and GPT models\s+Five Hour Limit Remaining", true),
                (r"Claude[^\n]{0,40}?(?:5[\s-]*h(?:our)?|Five Hour|5時間)[^\n]{0,30}?(?:Remaining|残り)", true),
                (r"Claude[^\n]{0,40}?(?:5[\s-]*h(?:our)?|Five Hour|5時間)[^\n]{0,30}?(?:Used|使用済み|使用中)", false),
            ],
        },
        MetricPatternSpec {
            id: "c_7d",
            short_label: "C 7d",
            full_label: "Claude/GPT weekly limit",
            patterns: &[
                (r"Claude and GPT models\s+Weekly Limit Remaining", true),
                (r"Claude[^\n]{0,40}?(?:Weekly|7[\s-]*d(?:ay)?|週間)[^\n]{0,30}?(?:Remaining|残り)", true),
                (r"Claude[^\n]{0,40}?(?:Weekly|7[\s-]*d(?:ay)?|週間)[^\n]{0,30}?(?:Used|使用済み|使用中)", false),
            ],
        },
    ];

    let mut metrics = Vec::with_capacity(4);
    let mut matched_count = 0usize;
    let mut strict_cli_matches = 0usize;
    let mut has_signal = false;

    for spec in SPECS {
        let mut found = None;
        for (idx, (pattern, is_remaining)) in spec.patterns.iter().enumerate() {
            if let Some(hit) = parse_antigravity_row(text, pattern, *is_remaining, now_utc, offset)
            {
                if idx == 0 {
                    strict_cli_matches += 1;
                }
                found = Some(hit);
                break;
            }
        }

        if let Some((used_pct, reset_at, reset_label)) = found {
            matched_count += 1;
            if used_pct > 0.0 || reset_at.is_some() || reset_label != "--" {
                has_signal = true;
            }
            metrics.push(QuotaMetric {
                id: spec.id.to_string(),
                short_label: spec.short_label.to_string(),
                full_label: spec.full_label.to_string(),
                used_pct,
                reset_at,
                reset_label,
            });
        } else {
            metrics.push(QuotaMetric {
                id: spec.id.to_string(),
                short_label: spec.short_label.to_string(),
                full_label: spec.full_label.to_string(),
                used_pct: 0.0,
                reset_at: None,
                reset_label: "--".to_string(),
            });
        }
    }

    if matched_count == 0 {
        return Err("could not extract Antigravity quota metrics from output".to_string());
    }

    // Reject false-positive empty snapshots where every metric is 0% with no reset time,
    // unless at least 2 explicit CLI `Limit Remaining` rows were matched verbatim.
    if !has_signal && strict_cli_matches < 2 {
        return Err(
            "Antigravity quota page not verified (rejected all-0% snapshot without reset timestamps)"
                .to_string(),
        );
    }

    Ok(metrics)
}

/// Validates that a WebView snapshot for Antigravity comes from a real `Usage` modal
/// and never overwrites existing values with an accidental all-0% placeholder.
pub fn parse_antigravity_webview_text_with_offset(
    text: &str,
    now_utc: DateTime<Utc>,
    offset: FixedOffset,
) -> Result<Vec<QuotaMetric>, String> {
    // Primary path: exact sectioned `Settings -> Usage` modal (`Gemini Models` + `Limit Remaining`)
    if let Some((metrics, matched_rows)) = parse_antigravity_sectioned_modal(text, now_utc, offset)
    {
        let any_signal = metrics
            .iter()
            .any(|m| m.used_pct > 0.0 || m.reset_at.is_some() || m.reset_label != "--");
        if any_signal || matched_rows >= 4 {
            return Ok(metrics);
        }
    }

    let has_quota_heading = Regex::new(
        r"(?i)(?:five\s+hour\s+limit|weekly\s+limit|limit\s+remaining|models\s*&\s*usage|使用量上限|利用状況)",
    )
    .map(|r| r.is_match(text))
    .unwrap_or(false);

    if !has_quota_heading {
        return Err("Antigravity quota heading not found on page".to_string());
    }

    let metrics = parse_antigravity_quota_text_with_offset(text, now_utc, offset)?;
    let any_meaningful = metrics
        .iter()
        .any(|m| m.used_pct > 0.0 || m.reset_at.is_some() || m.reset_label != "--");
    if !any_meaningful {
        return Err(
            "Antigravity WebView snapshot had all 0% metrics without reset timestamps".to_string(),
        );
    }
    Ok(metrics)
}

pub fn parse_antigravity_webview_text(
    text: &str,
    now_utc: DateTime<Utc>,
) -> Result<Vec<QuotaMetric>, String> {
    parse_antigravity_webview_text_with_offset(text, now_utc, local_fixed_offset())
}

pub fn parse_antigravity_quota_text(
    text: &str,
    now_utc: DateTime<Utc>,
) -> Result<Vec<QuotaMetric>, String> {
    parse_antigravity_quota_text_with_offset(text, now_utc, local_fixed_offset())
}

/// Parses JSON output from compatible CLIs (`agy usage --json`, `agy-quota --json`, `antigravity-usage --json`).
pub fn parse_antigravity_compat_json(
    raw: &str,
    now_utc: DateTime<Utc>,
) -> Result<Vec<QuotaMetric>, String> {
    let root: Value =
        serde_json::from_str(raw).map_err(|e| format!("invalid JSON quota payload: {}", e))?;

    let read_pct = |used_key: &str, rem_key: &str, nested: Option<&str>| -> Option<f64> {
        if let Some(v) = root.get(used_key).and_then(|v| v.as_f64()) {
            return Some(normalize_used_pct(v));
        }
        if let Some(v) = root.get(rem_key).and_then(|v| v.as_f64()) {
            return Some(remaining_to_used_pct(v));
        }
        if let Some(group) = nested {
            if let Some(obj) = root.get(group) {
                if let Some(v) = obj.get(used_key).and_then(|v| v.as_f64()) {
                    return Some(normalize_used_pct(v));
                }
                if let Some(v) = obj.get(rem_key).and_then(|v| v.as_f64()) {
                    return Some(remaining_to_used_pct(v));
                }
            }
        }
        None
    };

    let read_reset = |key: &str, nested: Option<&str>| -> (Option<String>, String) {
        let iso = root
            .get(key)
            .and_then(|v| v.as_str())
            .or_else(|| nested.and_then(|g| root.get(g)?.get(key)?.as_str()));
        if let Some(s) = iso {
            if !s.starts_with("1970-") {
                if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
                    let utc = dt.with_timezone(&Utc);
                    return (Some(utc.to_rfc3339()), format_short_reset(utc, now_utc));
                }
            }
        }
        (None, "--".to_string())
    };

    let g5 = read_pct("usage_5h_pct", "five_hour_remaining_pct", Some("gemini"));
    let g7 = read_pct("usage_7d_pct", "weekly_remaining_pct", Some("gemini"));
    let c5 = read_pct(
        "claude_5h_pct",
        "claude_five_hour_remaining_pct",
        Some("claude"),
    );
    let c7 = read_pct(
        "claude_7d_pct",
        "claude_weekly_remaining_pct",
        Some("claude"),
    );

    if g5.is_none() && g7.is_none() && c5.is_none() && c7.is_none() {
        return Err("JSON payload contains no recognized Antigravity quota fields".to_string());
    }

    let (r_g5_at, r_g5_lbl) = read_reset("reset_5h_at", Some("gemini"));
    let (r_g7_at, r_g7_lbl) = read_reset("reset_7d_at", Some("gemini"));
    let (r_c5_at, r_c5_lbl) = read_reset("claude_reset_5h_at", Some("claude"));
    let (r_c7_at, r_c7_lbl) = read_reset("claude_reset_7d_at", Some("claude"));

    Ok(vec![
        QuotaMetric {
            id: "g_5h".into(),
            short_label: "G 5h".into(),
            full_label: "Gemini 5-hour limit".into(),
            used_pct: g5.unwrap_or(0.0),
            reset_at: r_g5_at,
            reset_label: r_g5_lbl,
        },
        QuotaMetric {
            id: "g_7d".into(),
            short_label: "G 7d".into(),
            full_label: "Gemini weekly limit".into(),
            used_pct: g7.unwrap_or(0.0),
            reset_at: r_g7_at,
            reset_label: r_g7_lbl,
        },
        QuotaMetric {
            id: "c_5h".into(),
            short_label: "C 5h".into(),
            full_label: "Claude/GPT 5-hour limit".into(),
            used_pct: c5.unwrap_or(0.0),
            reset_at: r_c5_at,
            reset_label: r_c5_lbl,
        },
        QuotaMetric {
            id: "c_7d".into(),
            short_label: "C 7d".into(),
            full_label: "Claude/GPT weekly limit".into(),
            used_pct: c7.unwrap_or(0.0),
            reset_at: r_c7_at,
            reset_label: r_c7_lbl,
        },
    ])
}

fn month_name_to_num(name: &str) -> Option<u32> {
    match name.to_ascii_lowercase().get(..3)? {
        "jan" => Some(1),
        "feb" => Some(2),
        "mar" => Some(3),
        "apr" => Some(4),
        "may" => Some(5),
        "jun" => Some(6),
        "jul" => Some(7),
        "aug" => Some(8),
        "sep" => Some(9),
        "oct" => Some(10),
        "nov" => Some(11),
        "dec" => Some(12),
        _ => None,
    }
}

fn to_24h(hour: u32, ampm: Option<&str>) -> Option<u32> {
    match ampm.map(|s| s.to_ascii_uppercase()) {
        Some(ref s) if s == "AM" => {
            if !(1..=12).contains(&hour) {
                return None;
            }
            Some(if hour == 12 { 0 } else { hour })
        }
        Some(ref s) if s == "PM" => {
            if !(1..=12).contains(&hour) {
                return None;
            }
            Some(if hour == 12 { 12 } else { hour + 12 })
        }
        _ => {
            if hour > 23 {
                None
            } else {
                Some(hour)
            }
        }
    }
}

/// Resolves a month/day (with optional local HH:MM) relative to `now_utc` in `offset`.
/// - When time is provided (e.g. "12月23日の19:38"): uses that exact local time on the current year,
///   rolling over to the next year only when the timestamp is strictly before `now_utc`.
/// - When time is omitted (e.g. "12月23日にリセット"): if the date matches today, uses 23:59:59 local
///   so it is not misclassified as already expired ("now"); if earlier than today, rolls to next year.
pub fn resolve_month_day_time_utc(
    month: u32,
    day: u32,
    hour_min: Option<(u32, u32)>,
    now_utc: DateTime<Utc>,
    offset: FixedOffset,
) -> Option<DateTime<Utc>> {
    let local_now = now_utc.with_timezone(&offset);
    let base_year = local_now.year();

    let build_for_year = |year: i32, (h, m, s): (u32, u32, u32)| -> Option<DateTime<Utc>> {
        let date = NaiveDate::from_ymd_opt(year, month, day)?;
        let naive = date.and_hms_opt(h, m, s)?;
        offset
            .from_local_datetime(&naive)
            .single()
            .map(|dt| dt.with_timezone(&Utc))
    };

    if let Some((hour, minute)) = hour_min {
        if let Some(dt_this_year) = build_for_year(base_year, (hour, minute, 0)) {
            if dt_this_year > now_utc {
                return Some(dt_this_year);
            }
        }
        return build_for_year(base_year + 1, (hour, minute, 0));
    }

    let today = local_now.date_naive();
    if let Some(candidate_date) = NaiveDate::from_ymd_opt(base_year, month, day) {
        if candidate_date > today {
            return build_for_year(base_year, (0, 0, 0));
        }
        if candidate_date == today {
            return build_for_year(base_year, (23, 59, 59));
        }
    }
    build_for_year(base_year + 1, (0, 0, 0))
}

pub fn resolve_hhmm_utc(
    hour: u32,
    minute: u32,
    now_utc: DateTime<Utc>,
    offset: FixedOffset,
) -> Option<DateTime<Utc>> {
    let local_now = now_utc.with_timezone(&offset);
    let mut date = local_now.date_naive();
    let naive = date.and_hms_opt(hour, minute, 0)?;
    let mut dt = offset.from_local_datetime(&naive).single()?;
    if dt.with_timezone(&Utc) <= now_utc {
        date = date.succ_opt()?;
        let next_naive = date.and_hms_opt(hour, minute, 0)?;
        dt = offset.from_local_datetime(&next_naive).single()?;
    }
    Some(dt.with_timezone(&Utc))
}

/// Parses Gemini usage modal text (Japanese or English) into 5h and 7d used metrics,
/// using `offset` as the local timezone reference.
pub fn parse_gemini_usage_text_with_offset(
    text: &str,
    now_utc: DateTime<Utc>,
    offset: FixedOffset,
) -> Result<Vec<QuotaMetric>, String> {
    let has_heading = text.contains("使用量上限")
        || text.contains("現在の使用量")
        || Regex::new(r"(?i)usage\s+limits?")
            .map(|r| r.is_match(text))
            .unwrap_or(false);
    if !has_heading {
        return Err("Gemini usage section not detected in text".to_string());
    }

    let pct_re = Regex::new(r"(?i)(\d{1,3})\s*%\s*(?:使用中|使用済み|used)")
        .map_err(|e| e.to_string())?;
    let pcts: Vec<f64> = pct_re
        .captures_iter(text)
        .filter_map(|c| c.get(1)?.as_str().parse::<f64>().ok())
        .map(normalize_used_pct)
        .collect();

    if pcts.is_empty() {
        return Err("no usage percentages found in Gemini text".to_string());
    }

    let pct_5h = pcts[0];
    let pct_7d = if pcts.len() >= 2 { pcts[1] } else { pcts[0] };

    // Extract 7d reset FIRST (with optional HH:MM) so we don't confuse "12月23日の19:38にリセット" with 5h time-only reset.
    let re_7d_jp = Regex::new(
        r"(\d{1,2})月(\d{1,2})日(?:(?:の|\s)*(\d{1,2}):(\d{2}))?[^\n]*?リセット",
    )
    .map_err(|e| e.to_string())?;
    let re_7d_en = Regex::new(
        r"(?i)resets?\s+(?:on\s+)?([A-Za-z]{3,9})\s+(\d{1,2})(?:(?:,?\s+at|\s*,)?\s+(\d{1,2}):(\d{2})\s*(AM|PM)?)?",
    )
    .map_err(|e| e.to_string())?;

    let mut matched_7d_span: Option<(usize, usize)> = None;
    let (reset_7d_at, reset_7d_label) = if let Some(cap) = re_7d_jp.captures(text) {
        if let Some(m) = cap.get(0) {
            matched_7d_span = Some((m.start(), m.end()));
        }
        let mon: u32 = cap[1].parse().unwrap_or(1);
        let day: u32 = cap[2].parse().unwrap_or(1);
        let hm = match (cap.get(3), cap.get(4)) {
            (Some(h), Some(m)) => Some((
                h.as_str().parse::<u32>().unwrap_or(0),
                m.as_str().parse::<u32>().unwrap_or(0),
            )),
            _ => None,
        };
        if let Some(utc) = resolve_month_day_time_utc(mon, day, hm, now_utc, offset) {
            (
                Some(utc.to_rfc3339()),
                format_short_reset_with_offset(utc, now_utc, offset),
            )
        } else {
            (None, format!("{}/{}", mon, day))
        }
    } else if let Some(cap) = re_7d_en.captures(text) {
        if let Some(m) = cap.get(0) {
            matched_7d_span = Some((m.start(), m.end()));
        }
        let mon = month_name_to_num(&cap[1]).unwrap_or(1);
        let day: u32 = cap[2].parse().unwrap_or(1);
        let hm = match (cap.get(3), cap.get(4)) {
            (Some(h), Some(m)) => {
                let raw_h = h.as_str().parse::<u32>().unwrap_or(0);
                let raw_m = m.as_str().parse::<u32>().unwrap_or(0);
                let ampm = cap.get(5).map(|x| x.as_str());
                to_24h(raw_h, ampm).map(|h24| (h24, raw_m))
            }
            _ => None,
        };
        if let Some(utc) = resolve_month_day_time_utc(mon, day, hm, now_utc, offset) {
            (
                Some(utc.to_rfc3339()),
                format_short_reset_with_offset(utc, now_utc, offset),
            )
        } else {
            (None, format!("{}/{}", mon, day))
        }
    } else {
        (None, "--".to_string())
    };

    // Strip the matched 7d clause when searching for time-only 5h reset ("16:38にリセット" / "Resets at 4:38 PM")
    let text_for_5h = if let Some((s, e)) = matched_7d_span {
        format!("{}\n{}", &text[..s], &text[e..])
    } else {
        text.to_string()
    };

    let re_5h = Regex::new(
        r"(?i)(?:(\d{1,2}):(\d{2})\s*にリセット|resets?\s+at\s+(\d{1,2}):(\d{2})\s*(AM|PM)?)",
    )
    .map_err(|e| e.to_string())?;
    let (reset_5h_at, reset_5h_label) = if let Some(cap) = re_5h.captures(&text_for_5h) {
        let raw_h: u32 = cap
            .get(1)
            .or_else(|| cap.get(3))
            .and_then(|m| m.as_str().parse().ok())
            .unwrap_or(0);
        let raw_m: u32 = cap
            .get(2)
            .or_else(|| cap.get(4))
            .and_then(|m| m.as_str().parse().ok())
            .unwrap_or(0);
        let ampm = cap.get(5).map(|x| x.as_str());
        if let Some(h24) = to_24h(raw_h, ampm) {
            if let Some(utc) = resolve_hhmm_utc(h24, raw_m, now_utc, offset) {
                (
                    Some(utc.to_rfc3339()),
                    format_short_reset_with_offset(utc, now_utc, offset),
                )
            } else {
                (None, format!("{:02}:{:02}", h24, raw_m))
            }
        } else {
            (None, "--".to_string())
        }
    } else {
        (None, "--".to_string())
    };

    Ok(vec![
        QuotaMetric {
            id: "5h".into(),
            short_label: "5h".into(),
            full_label: "5-hour limit".into(),
            used_pct: pct_5h,
            reset_at: reset_5h_at,
            reset_label: reset_5h_label,
        },
        QuotaMetric {
            id: "7d".into(),
            short_label: "7d".into(),
            full_label: "Weekly limit".into(),
            used_pct: pct_7d,
            reset_at: reset_7d_at,
            reset_label: reset_7d_label,
        },
    ])
}

pub fn parse_gemini_usage_text(
    text: &str,
    now_utc: DateTime<Utc>,
) -> Result<Vec<QuotaMetric>, String> {
    parse_gemini_usage_text_with_offset(text, now_utc, local_fixed_offset())
}

/// Parses Muse usage page text (Japanese or English) into weekly metric and optional extra tokens.
pub fn parse_muse_usage_text_with_offset(
    text: &str,
    now_utc: DateTime<Utc>,
    offset: FixedOffset,
) -> Result<(Vec<QuotaMetric>, Option<String>), String> {
    let has_section = text.contains("利用状況")
        || text.contains("1週間の上限")
        || Regex::new(r"(?i)weekly\s+limit|\busage\b")
            .map(|r| r.is_match(text))
            .unwrap_or(false);
    if !has_section {
        return Err("Muse usage section not detected in text".to_string());
    }

    let pct_re = Regex::new(r"(?i)(\d{1,3})\s*%\s*(?:使用済み|使用中|used)")
        .map_err(|e| e.to_string())?;
    let pct = pct_re
        .captures(text)
        .and_then(|c| c.get(1)?.as_str().parse::<f64>().ok())
        .map(normalize_used_pct)
        .ok_or_else(|| "no usage percentage found in Muse text".to_string())?;

    let re_jp = Regex::new(
        r"(\d{1,2})月(\d{1,2})日(?:(?:の|\s)*(\d{1,2}):(\d{2}))?[^\n]*?リセット",
    )
    .map_err(|e| e.to_string())?;
    let re_en = Regex::new(
        r"(?i)resets?\s+(?:on\s+)?([A-Za-z]{3,9})\s+(\d{1,2})(?:(?:,?\s+at|\s*,)?\s+(\d{1,2}):(\d{2})\s*(AM|PM)?)?",
    )
    .map_err(|e| e.to_string())?;

    let (reset_at, reset_label) = if let Some(cap) = re_jp.captures(text) {
        let mon: u32 = cap[1].parse().unwrap_or(1);
        let day: u32 = cap[2].parse().unwrap_or(1);
        let hm = match (cap.get(3), cap.get(4)) {
            (Some(h), Some(m)) => Some((
                h.as_str().parse::<u32>().unwrap_or(0),
                m.as_str().parse::<u32>().unwrap_or(0),
            )),
            _ => None,
        };
        if let Some(utc) = resolve_month_day_time_utc(mon, day, hm, now_utc, offset) {
            (
                Some(utc.to_rfc3339()),
                format_short_reset_with_offset(utc, now_utc, offset),
            )
        } else {
            (None, format!("{}/{}", mon, day))
        }
    } else if let Some(cap) = re_en.captures(text) {
        let mon = month_name_to_num(&cap[1]).unwrap_or(1);
        let day: u32 = cap[2].parse().unwrap_or(1);
        let hm = match (cap.get(3), cap.get(4)) {
            (Some(h), Some(m)) => {
                let raw_h = h.as_str().parse::<u32>().unwrap_or(0);
                let raw_m = m.as_str().parse::<u32>().unwrap_or(0);
                let ampm = cap.get(5).map(|x| x.as_str());
                to_24h(raw_h, ampm).map(|h24| (h24, raw_m))
            }
            _ => None,
        };
        if let Some(utc) = resolve_month_day_time_utc(mon, day, hm, now_utc, offset) {
            (
                Some(utc.to_rfc3339()),
                format_short_reset_with_offset(utc, now_utc, offset),
            )
        } else {
            (None, format!("{}/{}", mon, day))
        }
    } else {
        (None, "--".to_string())
    };

    let extra_jp = Regex::new(r"(?i)追加(?:の)?トークン[^\n]*?([0-9.,]+\s*(?:億|万|[BMK]))")
        .map_err(|e| e.to_string())?;
    let extra_en = Regex::new(r"(?i)extra\s+tokens?[^\n]*?([0-9.,]+\s*[BMK]?)")
        .map_err(|e| e.to_string())?;

    let extra_tokens = extra_jp
        .captures(text)
        .or_else(|| extra_en.captures(text))
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().trim().to_string())
        .filter(|s| !s.is_empty() && s != "0");

    let metrics = vec![QuotaMetric {
        id: "7d".into(),
        short_label: "7d".into(),
        full_label: "Weekly limit".into(),
        used_pct: pct,
        reset_at,
        reset_label,
    }];

    Ok((metrics, extra_tokens))
}

pub fn parse_muse_usage_text(
    text: &str,
    now_utc: DateTime<Utc>,
) -> Result<(Vec<QuotaMetric>, Option<String>), String> {
    parse_muse_usage_text_with_offset(text, now_utc, local_fixed_offset())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn jst_offset() -> FixedOffset {
        FixedOffset::east_opt(9 * 3600).unwrap()
    }

    fn fixed_now() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-12-23T06:00:00Z")
            .unwrap()
            .with_timezone(&Utc)
    }

    #[test]
    fn converts_remaining_to_used_with_clamping() {
        assert_eq!(remaining_to_used_pct(100.0), 0.0);
        assert_eq!(remaining_to_used_pct(91.0), 9.0);
        assert_eq!(remaining_to_used_pct(0.0), 100.0);
        assert_eq!(remaining_to_used_pct(120.0), 0.0);
        assert_eq!(remaining_to_used_pct(-10.0), 100.0);
    }

    #[test]
    fn parses_antigravity_cli_and_webview_used_and_remaining_formats() {
        let raw_cli = r#"
Gemini Models Five Hour Limit Remaining 88% 2026-12-23T10:12:00Z
Gemini Models Weekly Limit Remaining 91% 2026-12-28T14:00:00Z
Claude and GPT models Five Hour Limit Remaining 100% 1970-01-01T00:00:00Z
Claude and GPT models Weekly Limit Remaining 75% 2026-12-29 12:30 UTC
"#;
        let metrics =
            parse_antigravity_quota_text_with_offset(raw_cli, fixed_now(), jst_offset()).unwrap();
        assert_eq!(metrics.len(), 4);
        assert_eq!(metrics[0].short_label, "G 5h");
        assert_eq!(metrics[0].used_pct, 12.0);
        assert_eq!(metrics[0].reset_label, "4h12m");
        assert_eq!(metrics[1].used_pct, 9.0);
        assert_eq!(metrics[2].used_pct, 0.0);
        assert_eq!(metrics[2].reset_label, "--");
        assert_eq!(metrics[3].used_pct, 25.0);

        // Web UI phrasing with direct used % and Japanese remaining %
        let raw_web = r#"
Models & Usage
Gemini 5-hour Used 34% 2026-12-23T09:15:00Z
Gemini 週間 残り 80%
Claude 5時間 使用済み 15%
Claude Weekly Remaining 60%
"#;
        let m_web =
            parse_antigravity_webview_text_with_offset(raw_web, fixed_now(), jst_offset()).unwrap();
        assert_eq!(m_web[0].used_pct, 34.0);
        assert_eq!(m_web[0].reset_label, "3h15m");
        assert_eq!(m_web[1].used_pct, 20.0);
        assert_eq!(m_web[2].used_pct, 15.0);
        assert_eq!(m_web[3].used_pct, 40.0);
    }

    #[test]
    fn rejects_antigravity_all_zero_false_positive_without_reset() {
        // Marketing or generic page text that accidentally mentions "Gemini ... weekly ... remaining 100%"
        let marketing = "Antigravity Quota Overview: Gemini weekly remaining 100% on new accounts.";
        assert!(
            parse_antigravity_quota_text_with_offset(marketing, fixed_now(), jst_offset()).is_err()
        );
        assert!(
            parse_antigravity_webview_text_with_offset(marketing, fixed_now(), jst_offset())
                .is_err()
        );

        // Even with a heading, all 0% with no reset timestamps must be rejected for WebView
        let empty_webview = "Models & Usage\nGemini 5-hour Used 0%\nClaude Weekly Used 0%";
        assert!(
            parse_antigravity_webview_text_with_offset(empty_webview, fixed_now(), jst_offset())
                .is_err()
        );

        // Genuine CLI output with multiple explicit `Limit Remaining` rows at 100% (unused) IS accepted
        let genuine_unused_cli = r#"
Gemini Models Five Hour Limit Remaining 100% 1970-01-01T00:00:00Z
Gemini Models Weekly Limit Remaining 100% 1970-01-01T00:00:00Z
Claude and GPT models Five Hour Limit Remaining 100% 1970-01-01T00:00:00Z
Claude and GPT models Weekly Limit Remaining 100% 1970-01-01T00:00:00Z
"#;
        let parsed =
            parse_antigravity_quota_text_with_offset(genuine_unused_cli, fixed_now(), jst_offset())
                .unwrap();
        assert_eq!(parsed.len(), 4);
        assert!(parsed.iter().all(|m| m.used_pct == 0.0 && m.reset_label == "--"));
    }

    #[test]
    fn parses_real_antigravity_remote_usage_modal_text_and_relative_refresh() {
        let now = DateTime::parse_from_rfc3339("2026-12-23T18:00:00+09:00")
            .unwrap()
            .with_timezone(&Utc);
        let modal_text = r#"
Settings
AGENT
Usage

Gemini Models
Weekly Limit Remaining
83%
You have used some of your weekly limit, it will fully refresh in 5 days, 5 hours.
Five Hour Limit Remaining
73%
You have used some of your 5-hour limit, it will fully refresh in 3 hours, 1 minute.

Claude and GPT models
Weekly Limit Remaining
100%
Five Hour Limit Remaining
100%
"#;

        let metrics =
            parse_antigravity_webview_text_with_offset(modal_text, now, jst_offset()).unwrap();
        assert_eq!(metrics.len(), 4);

        // G 5h: 73% remaining -> 27% used, +3h1m -> 3h01m
        assert_eq!(metrics[0].short_label, "G 5h");
        assert_eq!(metrics[0].used_pct, 27.0);
        assert_eq!(metrics[0].reset_label, "3h01m");
        assert_eq!(
            metrics[0].reset_at.as_deref(),
            Some("2026-12-23T12:01:00+00:00")
        );

        // G 7d: 83% remaining -> 17% used, +5d5h -> 12/28
        assert_eq!(metrics[1].short_label, "G 7d");
        assert_eq!(metrics[1].used_pct, 17.0);
        assert_eq!(metrics[1].reset_label, "12/28");
        assert_eq!(
            metrics[1].reset_at.as_deref(),
            Some("2026-12-28T14:00:00+00:00")
        );

        // C 5h / C 7d: 100% remaining -> 0% used, no refresh text -> "--"
        assert_eq!(metrics[2].short_label, "C 5h");
        assert_eq!(metrics[2].used_pct, 0.0);
        assert!(metrics[2].reset_at.is_none());
        assert_eq!(metrics[2].reset_label, "--");

        assert_eq!(metrics[3].short_label, "C 7d");
        assert_eq!(metrics[3].used_pct, 0.0);
        assert!(metrics[3].reset_at.is_none());
        assert_eq!(metrics[3].reset_label, "--");
    }

    #[test]
    fn parses_antigravity_compat_json() {
        let raw = r#"{
            "gemini": {
                "five_hour_remaining_pct": 60,
                "weekly_remaining_pct": 85,
                "reset_5h_at": "2026-12-23T09:30:00Z"
            },
            "claude_5h_pct": 15,
            "claude_7d_pct": 40
        }"#;
        let metrics = parse_antigravity_compat_json(raw, fixed_now()).unwrap();
        assert_eq!(metrics[0].used_pct, 40.0);
        assert_eq!(metrics[0].reset_label, "3h30m");
        assert_eq!(metrics[1].used_pct, 15.0);
        assert_eq!(metrics[2].used_pct, 15.0);
        assert_eq!(metrics[3].used_pct, 40.0);
    }

    #[test]
    fn regression_gemini_7d_same_day_with_time_in_jst_is_not_now() {
        // Real-device regression case:
        // Now = 2026-12-23 16:35:00 JST (07:35:00 UTC)
        // 5h resets at 16:38 JST (3m remaining)
        // 7d resets at "12月23日の19:38にリセットされます" (3h03m remaining, MUST NOT be "now")
        let now_jst = DateTime::parse_from_rfc3339("2026-12-23T16:35:00+09:00")
            .unwrap()
            .with_timezone(&Utc);
        let jp_text = "使用量上限\n現在の使用量\n45% 使用中 16:38にリセット\n20% 使用中 12月23日の19:38にリセットされます";

        let metrics = parse_gemini_usage_text_with_offset(jp_text, now_jst, jst_offset()).unwrap();
        assert_eq!(metrics[0].used_pct, 45.0);
        assert_eq!(metrics[0].reset_label, "3m");
        assert_eq!(metrics[1].used_pct, 20.0);
        assert_eq!(metrics[1].reset_label, "3h03m");

        let expected_7d = DateTime::parse_from_rfc3339("2026-12-23T19:38:00+09:00")
            .unwrap()
            .with_timezone(&Utc)
            .to_rfc3339();
        assert_eq!(metrics[1].reset_at.as_deref(), Some(expected_7d.as_str()));
    }

    #[test]
    fn regression_gemini_year_rollover_jp_and_en() {
        // Dec 31 23:00 JST -> "1月2日の10:00にリセットされます" must resolve to next year (2027-01-02 10:00 JST)
        let new_years_eve = DateTime::parse_from_rfc3339("2026-12-31T23:00:00+09:00")
            .unwrap()
            .with_timezone(&Utc);
        let jp = "使用量上限\n10% 使用中 01:00にリセット\n30% 使用中 1月2日の10:00にリセットされます";
        let m_jp =
            parse_gemini_usage_text_with_offset(jp, new_years_eve, jst_offset()).unwrap();
        let expected_jp = DateTime::parse_from_rfc3339("2027-01-02T10:00:00+09:00")
            .unwrap()
            .with_timezone(&Utc)
            .to_rfc3339();
        assert_eq!(m_jp[1].reset_at.as_deref(), Some(expected_jp.as_str()));
        assert_eq!(m_jp[1].reset_label, "1/2");

        // English 12-hour PM format with year rollover
        let en = "Usage limits\n15% used Resets at 1:30 AM\n55% used Resets on Jan 2 at 7:38 PM";
        let m_en =
            parse_gemini_usage_text_with_offset(en, new_years_eve, jst_offset()).unwrap();
        let expected_en = DateTime::parse_from_rfc3339("2027-01-02T19:38:00+09:00")
            .unwrap()
            .with_timezone(&Utc)
            .to_rfc3339();
        assert_eq!(m_en[1].reset_at.as_deref(), Some(expected_en.as_str()));
        assert_eq!(m_en[1].reset_label, "1/2");
    }

    #[test]
    fn parses_muse_usage_with_and_without_extra_tokens() {
        let jp_none =
            "利用状況\n1週間の上限\n35% 使用済み\n12月31日にリセット\n追加のトークン: なし";
        let (m1, extra1) =
            parse_muse_usage_text_with_offset(jp_none, fixed_now(), jst_offset()).unwrap();
        assert_eq!(m1[0].used_pct, 35.0);
        assert_eq!(m1[0].reset_label, "12/31");
        assert!(extra1.is_none());

        let en_extra = "Usage\nWeekly limit 80% used\nResets on Jan 5\nExtra tokens: 1.5M";
        let (m2, extra2) =
            parse_muse_usage_text_with_offset(en_extra, fixed_now(), jst_offset()).unwrap();
        assert_eq!(m2[0].used_pct, 80.0);
        assert_eq!(m2[0].reset_label, "1/5");
        assert_eq!(extra2.as_deref(), Some("1.5M"));
    }

    #[test]
    fn evaluates_staleness_at_four_hours() {
        let now = fixed_now();
        assert!(!is_timestamp_stale("2026-12-23T02:00:01Z", now, 4));
        assert!(is_timestamp_stale("2026-12-23T02:00:00Z", now, 4));
        assert!(is_timestamp_stale("2026-12-22T20:00:00Z", now, 4));
    }

    #[test]
    fn formats_short_reset_windows() {
        let now = fixed_now();
        let past = now - chrono::Duration::seconds(10);
        let in_45m = now + chrono::Duration::minutes(45);
        let in_4h12m = now + chrono::Duration::hours(4) + chrono::Duration::minutes(12);
        let in_23h59m = now + chrono::Duration::hours(23) + chrono::Duration::minutes(59);

        assert_eq!(format_short_reset_with_offset(past, now, jst_offset()), "now");
        assert_eq!(
            format_short_reset_with_offset(in_45m, now, jst_offset()),
            "45m"
        );
        assert_eq!(
            format_short_reset_with_offset(in_4h12m, now, jst_offset()),
            "4h12m"
        );
        assert_eq!(
            format_short_reset_with_offset(in_23h59m, now, jst_offset()),
            "23h59m"
        );
    }
}
