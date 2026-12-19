// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 B612S <sem.alimov@inbox.ru>

use chrono::TimeZone;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::paths;

/// Tag prefix that marks which backup rule produced a snapshot. The whole tag
/// is `kustos-rule:<rule id>` and lives next to the generic `kustos` tag.
pub const RULE_TAG_PREFIX: &str = "kustos-rule:";

pub const PASSWORD_MODE_PER_RULE: &str = "per_rule";
pub const PASSWORD_MODE_COMMON: &str = "common";

pub const SCHEDULE_INTERVAL: &str = "interval";
/// A date-and-time schedule, mapped to one or more systemd `OnCalendar=`
/// lines. `times` holds the clock times, `days` selects which dates match.
pub const SCHEDULE_CALENDAR: &str = "calendar";

/// Legacy mode names. Old configurations used `daily` and `weekly` as the
/// whole schedule mode; they are read once and rewritten as `calendar` with a
/// `days` selector.
pub const SCHEDULE_DAILY: &str = "daily";
pub const SCHEDULE_WEEKLY: &str = "weekly";

/// Every day.
pub const DAYS_EVERY: &str = "every";
/// Monday to Friday.
pub const DAYS_WEEKDAYS: &str = "weekdays";
/// Saturday and Sunday.
pub const DAYS_WEEKENDS: &str = "weekends";
/// The weekdays listed in `weekdays`.
pub const DAYS_CUSTOM: &str = "custom";
/// The month days listed in `monthdays`, or every `monthday_step` days
/// starting on the 1st.
pub const DAYS_MONTHLY: &str = "monthly";

fn default_schedule_mode() -> String {
    // A partial, hand-written schedule object without a mode keeps the old
    // interval semantics; complete new configurations always store a mode.
    SCHEDULE_INTERVAL.to_string()
}

fn default_schedule_minutes() -> u32 {
    60
}

fn default_schedule_times() -> Vec<String> {
    vec![default_schedule_time()]
}

fn default_schedule_time() -> String {
    "03:00".to_string()
}

fn default_schedule_days() -> String {
    DAYS_EVERY.to_string()
}

fn default_weekdays() -> Vec<u32> {
    vec![1, 2, 3, 4, 5]
}

fn default_monthdays() -> Vec<u32> {
    vec![1]
}

fn default_monthday_step() -> u32 {
    1
}

fn default_enabled() -> bool {
    true
}

fn default_password_mode() -> String {
    PASSWORD_MODE_PER_RULE.to_string()
}

fn default_common_key_id() -> String {
    String::new()
}

/// Minutes of inactivity before the unlocked backup passwords are forgotten.
/// `0` means "never lock automatically".
fn default_lock_timeout_minutes() -> u32 {
    15
}

/// Maximum number of unpinned snapshots kept per rule. `0` means no limit.
fn default_max_snapshots() -> u32 {
    100
}

/// When a rule runs automatically.
///
/// `interval` repeats every `minutes` after the previous run. All other
/// schedules use `calendar` and are turned into systemd `OnCalendar=` lines:
/// `times` may contain several clock times, and `days` selects the dates.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RuleSchedule {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_schedule_mode")]
    pub mode: String,
    /// Interval only. Kept in minutes so old configurations keep working.
    #[serde(default = "default_schedule_minutes")]
    pub minutes: u32,
    /// Calendar only. Sorted, unique `HH:MM` values; at least one. An empty
    /// value at load time means "default or legacy `time`", so it is not
    /// filled by serde.
    #[serde(default)]
    pub times: Vec<String>,
    /// One of the `DAYS_*` selectors.
    #[serde(default = "default_schedule_days")]
    pub days: String,
    /// ISO weekdays for `DAYS_CUSTOM` (1 = Monday … 7 = Sunday).
    #[serde(default = "default_weekdays")]
    pub weekdays: Vec<u32>,
    /// Days of the month for `DAYS_MONTHLY` (1 … 31).
    #[serde(default = "default_monthdays")]
    pub monthdays: Vec<u32>,
    /// `DAYS_MONTHLY` repetition: `3` means the 1st, 4th, 7th, … day.
    /// `1` means "use the explicit `monthdays` list".
    #[serde(default = "default_monthday_step")]
    pub monthday_step: u32,
    /// Random delay added by systemd, so many machines do not start at the
    /// exact same second. Zero disables it.
    #[serde(default)]
    pub delay_minutes: u32,
    /// systemd `Persistent=`: run a missed backup after the machine was off.
    #[serde(default = "default_enabled")]
    pub catch_up: bool,
    /// Legacy per-entry AC flag. It now lives on [`BackupRule`] because the
    /// systemd service is shared by every schedule of a rule; it is read from
    /// old configurations and never written back.
    #[serde(default, skip_serializing)]
    pub only_on_ac: bool,
    /// Legacy single time, read from old configurations and never written.
    #[serde(rename = "time", default, skip_serializing)]
    pub(crate) legacy_time: String,
}

impl Default for RuleSchedule {
    fn default() -> Self {
        Self {
            enabled: false,
            mode: SCHEDULE_CALENDAR.to_string(),
            minutes: default_schedule_minutes(),
            times: default_schedule_times(),
            days: default_schedule_days(),
            weekdays: default_weekdays(),
            monthdays: default_monthdays(),
            monthday_step: default_monthday_step(),
            delay_minutes: 0,
            catch_up: true,
            only_on_ac: false,
            legacy_time: String::new(),
        }
    }
}

impl RuleSchedule {
    /// Short, stable selector used by the QML editor.
    pub fn repeat(&self) -> &'static str {
        if self.mode == SCHEDULE_INTERVAL {
            return "interval";
        }
        match self.days.as_str() {
            DAYS_WEEKDAYS => "weekdays",
            DAYS_WEEKENDS => "weekends",
            DAYS_CUSTOM => "custom",
            DAYS_MONTHLY => "monthly",
            _ => "daily",
        }
    }

    fn normalize(&mut self) {
        // Old configurations had a single `time` next to the mode.
        if self.times.is_empty() && !self.legacy_time.trim().is_empty() {
            self.times.push(self.legacy_time.clone());
        }
        match self.mode.as_str() {
            SCHEDULE_DAILY => {
                self.mode = SCHEDULE_CALENDAR.to_string();
                self.days = DAYS_EVERY.to_string();
            }
            SCHEDULE_WEEKLY => {
                self.mode = SCHEDULE_CALENDAR.to_string();
                self.days = DAYS_CUSTOM.to_string();
            }
            SCHEDULE_CALENDAR => {}
            _ => self.mode = SCHEDULE_INTERVAL.to_string(),
        }
        self.minutes = self.minutes.clamp(5, 365 * 24 * 60);
        self.times = normalize_times(&self.times);
        if !matches!(
            self.days.as_str(),
            DAYS_EVERY | DAYS_WEEKDAYS | DAYS_WEEKENDS | DAYS_CUSTOM | DAYS_MONTHLY
        ) {
            self.days = DAYS_EVERY.to_string();
        }
        self.weekdays.retain(|day| (1..=7).contains(day));
        self.weekdays.sort_unstable();
        self.weekdays.dedup();
        if self.days == DAYS_CUSTOM && self.weekdays.is_empty() {
            self.weekdays = default_weekdays();
        }
        self.monthdays.retain(|day| (1..=31).contains(day));
        self.monthdays.sort_unstable();
        self.monthdays.dedup();
        self.monthday_step = self.monthday_step.clamp(1, 31);
        if self.days == DAYS_MONTHLY
            && self.monthday_step == 1
            && self.monthdays.is_empty()
        {
            self.monthdays = default_monthdays();
        }
        self.delay_minutes = self.delay_minutes.min(120);
        self.legacy_time.clear();
    }

    /// Human readable summary, used by the CLI and tests. QML builds its own
    /// localized version from the same fields.
    pub fn describe(&self) -> String {
        if !self.enabled {
            return "off".to_string();
        }
        if self.mode == SCHEDULE_INTERVAL {
            if self.minutes % (24 * 60) == 0 {
                let days = self.minutes / (24 * 60);
                return if days == 1 {
                    "every day".to_string()
                } else {
                    format!("every {days} days")
                };
            }
            if self.minutes % 60 == 0 {
                return format!("every {} h", self.minutes / 60);
            }
            return format!("every {} min", self.minutes);
        }

        let times = self.times.join(", ");
        match self.days.as_str() {
            DAYS_WEEKDAYS => format!("weekdays at {times}"),
            DAYS_WEEKENDS => format!("weekends at {times}"),
            DAYS_CUSTOM if self.weekdays.len() == 7 => format!("daily at {times}"),
            DAYS_CUSTOM => {
                let names = weekday_names(&self.weekdays);
                format!("weekly on {names} at {times}")
            }
            DAYS_MONTHLY if self.monthday_step > 1 => format!(
                "every {} day(s) of the month at {times}",
                self.monthday_step
            ),
            DAYS_MONTHLY => format!("monthly on days {} at {times}", join_days(&self.monthdays)),
            _ => format!("daily at {times}"),
        }
    }

    /// How old the newest snapshot may become before the rule is highlighted.
    /// This is a heuristic that follows the largest gap between two runs.
    pub fn stale_after_seconds(&self) -> i64 {
        if !self.enabled {
            return 2 * 86400;
        }
        if self.mode == SCHEDULE_INTERVAL {
            return (self.minutes as i64 * 60 * 2).max(2 * 3600);
        }
        match self.days.as_str() {
            DAYS_EVERY => 36 * 3600,
            DAYS_WEEKDAYS | DAYS_WEEKENDS => 4 * 86400,
            DAYS_CUSTOM => {
                if self.weekdays.is_empty() {
                    return 8 * 86400;
                }
                let mut largest = 1i64;
                for (index, day) in self.weekdays.iter().enumerate() {
                    let current = *day as i64;
                    let next = match self.weekdays.get(index + 1) {
                        Some(next) => *next as i64,
                        None => self.weekdays[0] as i64 + 7,
                    };
                    largest = largest.max(next - current);
                }
                ((largest + 1) * 86400).max(2 * 86400)
            }
            DAYS_MONTHLY if self.monthday_step > 1 => {
                ((self.monthday_step as i64 * 2) + 1) * 86400
            }
            DAYS_MONTHLY => (self.monthly_max_gap_days() + 7) * 86400,
            _ => 2 * 86400,
        }
    }

    /// Largest gap between two matching days of the month, including the gap
    /// from December to January. Scans two years so leap and short months are
    /// both represented; this keeps a rule on the 31st from looking stale in
    /// February.
    fn monthly_max_gap_days(&self) -> i64 {
        if self.monthdays.is_empty() {
            return 31;
        }
        let start = chrono::NaiveDate::from_ymd_opt(2024, 1, 1).unwrap();
        let mut previous: Option<chrono::NaiveDate> = None;
        let mut largest = 0i64;
        for offset in 0..=730i64 {
            let date = start + chrono::Duration::days(offset);
            if !self.monthdays.contains(&chrono::Datelike::day(&date)) {
                continue;
            }
            if let Some(previous) = previous {
                largest = largest.max((date - previous).num_days());
            }
            previous = Some(date);
        }
        if let Some(last) = previous {
            for offset in 1..=62i64 {
                let date = last + chrono::Duration::days(offset);
                if self.monthdays.contains(&chrono::Datelike::day(&date)) {
                    largest = largest.max(offset);
                    break;
                }
            }
        }
        largest.max(1)
    }

    /// The next `count` runs as Unix timestamps in the local time zone.
    /// Interval schedules are relative to the previous run and therefore have
    /// no predictable timestamps here.
    pub fn next_runs_epochs(&self, count: usize) -> Vec<i64> {
        if !self.enabled || self.mode != SCHEDULE_CALENDAR || count == 0 {
            return Vec::new();
        }
        let now = chrono::Local::now();
        let candidates = self.next_runs_naive(now.naive_local(), count + 2);
        let mut result = Vec::with_capacity(count);
        for naive in candidates {
            let timestamp = match chrono::Local.from_local_datetime(&naive) {
                chrono::LocalResult::Single(value) => value.timestamp(),
                // A repeated local time happens twice; the first occurrence
                // is the one a user expects in a preview.
                chrono::LocalResult::Ambiguous(first, _) => first.timestamp(),
                // A time skipped by a DST jump never happens.
                chrono::LocalResult::None => continue,
            };
            if timestamp > now.timestamp() {
                result.push(timestamp);
                if result.len() == count {
                    break;
                }
            }
        }
        result
    }

    /// Deterministic helper behind [`Self::next_runs_epochs`].
    pub fn next_runs_naive(
        &self,
        from: chrono::NaiveDateTime,
        count: usize,
    ) -> Vec<chrono::NaiveDateTime> {
        if self.mode != SCHEDULE_CALENDAR || count == 0 {
            return Vec::new();
        }
        let mut result = Vec::with_capacity(count);
        let start = from.date();
        for offset in 0..=400i64 {
            let date = start + chrono::Duration::days(offset);
            if !self.matches_date(date) {
                continue;
            }
            for time in &self.times {
                let Some((hour, minute)) = parse_time(time) else {
                    continue;
                };
                let Some(candidate) = date.and_hms_opt(hour, minute, 0) else {
                    continue;
                };
                if candidate <= from {
                    continue;
                }
                result.push(candidate);
                if result.len() == count {
                    return result;
                }
            }
        }
        result
    }

    fn matches_date(&self, date: chrono::NaiveDate) -> bool {
        let weekday = chrono::Datelike::weekday(&date).number_from_monday();
        match self.days.as_str() {
            DAYS_WEEKDAYS => weekday <= 5,
            DAYS_WEEKENDS => weekday >= 6,
            DAYS_CUSTOM => self.weekdays.contains(&weekday),
            DAYS_MONTHLY => {
                if self.monthday_step > 1 {
                    (chrono::Datelike::day(&date) - 1) % self.monthday_step == 0
                } else {
                    self.monthdays.contains(&chrono::Datelike::day(&date))
                }
            }
            _ => true,
        }
    }
}

fn weekday_names(days: &[u32]) -> String {
    const NAMES: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
    if days.len() == 7 {
        return "every day".to_string();
    }
    days.iter()
        .filter_map(|day| NAMES.get((*day as usize).saturating_sub(1)))
        .copied()
        .collect::<Vec<_>>()
        .join(", ")
}

fn join_days(days: &[u32]) -> String {
    days.iter()
        .map(|day| day.to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

/// One complete backup rule: what to copy, what to skip and when to run.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BackupRule {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    #[serde(default)]
    pub sources: Vec<String>,
    #[serde(default)]
    pub excludes: Vec<String>,
    /// Do not cross filesystem boundaries while scanning a source.
    #[serde(default)]
    pub one_file_system: bool,
    /// Skip files larger than this size (rustic suffix such as `2G`); empty
    /// means no limit.
    #[serde(default)]
    pub exclude_larger: String,
    /// Independent schedules for this rule. Each one becomes its own systemd
    /// timer; all share the rule's sources, exclusions and credential.
    #[serde(default)]
    pub schedules: Vec<RuleSchedule>,
    /// Wait for AC power before running the shared service.
    #[serde(default)]
    pub only_on_ac: bool,
    /// One old single schedule, migrated into `schedules` on load.
    #[serde(rename = "schedule", default, skip_serializing)]
    pub(crate) legacy_schedule: Option<RuleSchedule>,
    /// ID of the rustic key created from this rule's password. Empty until the
    /// user gives the rule its own password.
    #[serde(default)]
    pub key_id: String,
}

impl Default for BackupRule {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            enabled: true,
            sources: Vec::new(),
            excludes: Vec::new(),
            one_file_system: false,
            exclude_larger: String::new(),
            schedules: vec![RuleSchedule::default()],
            only_on_ac: false,
            legacy_schedule: None,
            key_id: String::new(),
        }
    }
}

impl BackupRule {
    pub fn new(id: String, name: String) -> Self {
        Self {
            id,
            name,
            ..Default::default()
        }
    }

    fn normalize(&mut self) {
        self.id = sanitize_id(&self.id);
        self.name = self.name.trim().to_string();
        self.sources = clean_paths(&self.sources);
        self.excludes = clean_paths(&self.excludes);
        self.exclude_larger = self.exclude_larger.trim().to_string();

        if let Some(mut legacy) = self.legacy_schedule.take() {
            self.only_on_ac |= legacy.only_on_ac;
            legacy.only_on_ac = false;
            if self.schedules.is_empty() {
                legacy.normalize();
                self.schedules.push(legacy);
            }
        }
        if self.schedules.is_empty() {
            self.schedules.push(RuleSchedule::default());
        }
        self.schedules.truncate(16);
        for schedule in &mut self.schedules {
            self.only_on_ac |= schedule.only_on_ac;
            schedule.only_on_ac = false;
            schedule.normalize();
        }
        if self.schedules.is_empty() {
            self.schedules.push(RuleSchedule::default());
        }

        // Key IDs are hexadecimal; anything else cannot come from rustic.
        self.key_id = self
            .key_id
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .collect();
    }

    /// Whether this rule has its own password (and therefore its own rustic
    /// key). A rule without one can still be opened with a repository key.
    pub fn has_password(&self) -> bool {
        !self.key_id.is_empty()
    }

    pub fn schedule_mut(&mut self, index: usize) -> Option<&mut RuleSchedule> {
        self.schedules.get_mut(index)
    }

    pub fn has_enabled_schedule(&self) -> bool {
        self.schedules.iter().any(|schedule| schedule.enabled)
    }

    /// Human-readable summary of every enabled schedule, for the CLI and logs.
    pub fn describe_schedules(&self) -> String {
        let parts: Vec<String> = self
            .schedules
            .iter()
            .filter(|schedule| schedule.enabled)
            .map(RuleSchedule::describe)
            .collect();
        if parts.is_empty() {
            "off".to_string()
        } else {
            parts.join("; ")
        }
    }

    /// The shortest stale threshold among the enabled schedules: if any
    /// schedule is frequent, the rule should not look overdue because another
    /// schedule is rare.
    pub fn stale_after_seconds(&self) -> i64 {
        self.schedules
            .iter()
            .filter(|schedule| schedule.enabled)
            .map(RuleSchedule::stale_after_seconds)
            .min()
            .unwrap_or(2 * 86400)
    }

    /// Union of the next runs of all enabled schedules.
    pub fn next_runs_epochs(&self, count: usize) -> Vec<i64> {
        if !self.enabled || count == 0 {
            return Vec::new();
        }
        let mut epochs: Vec<i64> = self
            .schedules
            .iter()
            .filter(|schedule| schedule.enabled)
            .flat_map(|schedule| schedule.next_runs_epochs(count + 2))
            .collect();
        epochs.sort_unstable();
        epochs.dedup();
        epochs.truncate(count);
        epochs
    }
}

/// Persisted settings, a single JSON document in
/// `$XDG_CONFIG_HOME/kustos/kustos.json`.
///
/// Older versions stored one global scope (`sources`, `excludes`,
/// `schedule_*`). Those fields are still read so an existing installation is
/// migrated into a single default rule, but they are never written back.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Config {
    pub repo: String,
    #[serde(default)]
    pub rules: Vec<BackupRule>,
    pub language: String,
    pub notifications: bool,
    /// Last window size in logical pixels. `0` means "use the default
    /// 960x640"; the window never shrinks below its 640x480 minimum.
    #[serde(default)]
    pub window_width: u32,
    #[serde(default)]
    pub window_height: u32,
    pub keep_hourly: u32,
    pub keep_daily: u32,
    pub keep_weekly: u32,
    /// Hard cap on the number of unpinned snapshots kept per rule. Older
    /// snapshots beyond this count are deleted even when the hourly/daily/
    /// weekly policy would keep them. `0` disables the limit.
    #[serde(default = "default_max_snapshots")]
    pub max_snapshots: u32,
    /// Minutes without user activity before the in-memory passwords are
    /// dropped; `0` keeps them until the application quits or the user locks.
    #[serde(default = "default_lock_timeout_minutes")]
    pub lock_timeout_minutes: u32,
    /// `per_rule`: every rule has its own viewing password.
    /// `common`: one password protects (and unlocks) all rules.
    #[serde(default = "default_password_mode")]
    pub password_mode: String,
    /// The rustic key created by the common password. Empty until the user
    /// sets one in Settings or in the password dialog.
    #[serde(default = "default_common_key_id")]
    pub common_key_id: String,
    /// Fingerprint of the repository's encrypted `config` file. Once set, a
    /// missing or different repository at `repo` is an error instead of a
    /// fresh `init`.
    #[serde(default)]
    pub repo_fingerprint: String,
    /// Timestamp (RFC 3339) of the last repository integrity check.
    #[serde(default)]
    pub last_check: String,
    #[serde(default)]
    pub last_check_ok: bool,
    /// Short human-readable result or error of that check.
    #[serde(default)]
    pub last_check_detail: String,

    #[serde(default, skip_serializing)]
    sources: Vec<String>,
    #[serde(default, skip_serializing)]
    excludes: Vec<String>,
    #[serde(default, skip_serializing)]
    schedule_enabled: bool,
    #[serde(default, skip_serializing)]
    schedule_minutes: u32,
}

impl Default for Config {
    fn default() -> Self {
        let home = paths::home();
        let data = PathBuf::from("/data");
        let repo = if data.is_dir() {
            data.join("Backup/kustos")
        } else {
            home.join("Backup/kustos")
        };
        Self {
            repo: repo.to_string_lossy().into_owned(),
            rules: vec![default_rule()],
            language: "auto".into(),
            notifications: true,
            window_width: 0,
            window_height: 0,
            keep_hourly: 24,
            keep_daily: 30,
            keep_weekly: 12,
            max_snapshots: default_max_snapshots(),
            lock_timeout_minutes: default_lock_timeout_minutes(),
            password_mode: default_password_mode(),
            common_key_id: default_common_key_id(),
            repo_fingerprint: String::new(),
            last_check: String::new(),
            last_check_ok: false,
            last_check_detail: String::new(),
            sources: Vec::new(),
            excludes: Vec::new(),
            schedule_enabled: false,
            schedule_minutes: 60,
        }
    }
}

fn default_rule() -> BackupRule {
    let mut rule = BackupRule::new("default".to_string(), "Home".to_string());
    rule.sources = default_sources();
    rule.excludes = default_excludes();
    rule
}

pub fn default_sources() -> Vec<String> {
    let home = paths::home();
    let candidates = [
        ".config",
        ".local",
        "Music",
        "Pictures",
        "Videos",
        ".bashrc",
        ".bash_profile",
    ];
    candidates
        .iter()
        .map(|c| home.join(c))
        .filter(|p| p.exists())
        .map(|p| p.to_string_lossy().into_owned())
        .collect()
}

pub fn recommended_excludes() -> Vec<String> {
    let home = paths::home();
    let share = home.join(".local/share");
    vec![
        share.join("baloo").to_string_lossy().into_owned(),
        share.join("akonadi").to_string_lossy().into_owned(),
        home.join(".cache").to_string_lossy().into_owned(),
        home.join(".var/app/*/cache").to_string_lossy().into_owned(),
    ]
}

pub fn default_excludes() -> Vec<String> {
    let share = paths::home().join(".local/share");
    let mut excludes = vec![
        share.join("Steam").to_string_lossy().into_owned(),
        share.join("twintaillauncher").to_string_lossy().into_owned(),
        share.join("Trash").to_string_lossy().into_owned(),
    ];
    for path in recommended_excludes() {
        if !excludes.contains(&path) {
            excludes.push(path);
        }
    }
    excludes
}

fn clean_paths(paths: &[String]) -> Vec<String> {
    let mut result = Vec::new();
    for path in paths {
        let path = path.trim();
        if path.is_empty() || result.iter().any(|known| known == path) {
            continue;
        }
        result.push(path.to_string());
    }
    result
}

fn sanitize_id(value: &str) -> String {
    value
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect()
}

/// Parses `HH:MM` without falling back to a default. Used for lists, where an
/// invalid entry is dropped instead of silently becoming 03:00.
fn parse_time(value: &str) -> Option<(u32, u32)> {
    let trimmed = value.trim();
    let (hours, minutes) = trimmed.split_once(':')?;
    let hours = hours.parse::<u32>().ok()?;
    let minutes = minutes.parse::<u32>().ok()?;
    if hours > 23 || minutes > 59 {
        return None;
    }
    Some((hours, minutes))
}

fn normalize_times(values: &[String]) -> Vec<String> {
    let mut times: Vec<String> = values
        .iter()
        .filter_map(|value| parse_time(value))
        .map(|(hours, minutes)| format!("{hours:02}:{minutes:02}"))
        .collect();
    times.sort();
    times.dedup();
    times.truncate(24);
    if times.is_empty() {
        vec![default_schedule_time()]
    } else {
        times
    }
}

impl Config {
    pub fn load() -> Self {
        let path = paths::config_file();
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(_) => {
                // A missing config next to a good backup usually means an
                // interrupted update; prefer the backup over defaults.
                if let Some(config) = read_backup(&path) {
                    crate::logln("config: restored from kustos.json.bak");
                    let _ = fs::copy(backup_path(&path), &path);
                    return config;
                }
                let mut config = Config::default();
                let _ = config.save_fresh();
                return config;
            }
        };
        match serde_json::from_str::<Config>(&text) {
            Ok(mut config) => {
                // Only a file without a `rules` key is an old single-scope
                // configuration. An explicit empty list means the user
                // removed every rule and must stay empty.
                let has_rules = serde_json::from_str::<serde_json::Value>(&text)
                    .map(|value| value.get("rules").is_some())
                    .unwrap_or(false);
                config.normalize(!has_rules);
                let adopted = config.adopt_repository_fingerprint();
                if !has_rules || adopted {
                    let _ = config.save();
                }
                config
            }
            Err(error) => {
                crate::logln(&format!("config: cannot parse {}: {error}", path.display()));
                let corrupt = path.with_extension("json.corrupt");
                let _ = fs::copy(&path, &corrupt);
                if let Some(mut config) = read_backup(&path) {
                    crate::logln("config: restored from kustos.json.bak");
                    let _ = fs::copy(backup_path(&path), &path);
                    config.normalize(false);
                    return config;
                }
                Config::default()
            }
        }
    }

    /// Reads `<repo>/config` and remembers its ID. Returns true when the ID
    /// was not known before.
    pub fn adopt_repository_fingerprint(&mut self) -> bool {
        if !self.repo_fingerprint.is_empty() {
            return false;
        }
        let Some(fingerprint) = repository_fingerprint(Path::new(&self.repo)) else {
            return false;
        };
        self.repo_fingerprint = fingerprint;
        true
    }

    /// The remembered ID, or the one in the on-disk config when this object
    /// predates it (a repository initialized earlier in the same session).
    fn expected_repo_fingerprint(&self) -> String {
        if !self.repo_fingerprint.is_empty() {
            return self.repo_fingerprint.clone();
        }
        let Ok(text) = fs::read_to_string(paths::config_file()) else {
            return String::new();
        };
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
            return String::new();
        };
        if value.get("repo").and_then(|value| value.as_str()) != Some(self.repo.as_str()) {
            return String::new();
        }
        value
            .get("repo_fingerprint")
            .and_then(|value| value.as_str())
            .unwrap_or_default()
            .to_string()
    }

    /// Refuses to create or use a repository that does not match the one this
    /// configuration was created with. A first run has no remembered ID and is
    /// therefore allowed to initialize a new repository.
    pub fn verify_repository(&self) -> Result<(), String> {
        let path = Path::new(&self.repo);
        let exists = path.join("config").is_file();
        let expected = self.expected_repo_fingerprint();
        if !exists {
            if !expected.is_empty() {
                return Err(format!(
                    "the repository was not found at {}; is the drive mounted?",
                    self.repo
                ));
            }
            if path.is_dir()
                && fs::read_dir(path)
                    .map(|mut entries| entries.next().is_some())
                    .unwrap_or(false)
            {
                return Err(format!(
                    "{} is not an empty repository folder; choose a new path or remove it",
                    self.repo
                ));
            }
            return Ok(());
        }
        if !expected.is_empty() {
            if let Some(fingerprint) = repository_fingerprint(path) {
                if fingerprint != expected {
                    return Err(format!(
                        "a different repository is mounted at {}",
                        self.repo
                    ));
                }
            }
        }
        Ok(())
    }

    /// Writes atomically and keeps the previous file as `kustos.json.bak`.
    /// Password key bindings that are still on disk are kept if this in-memory
    /// copy has lost them (a stale second window, a slow update, ...).
    pub fn save(&mut self) -> std::io::Result<()> {
        self.write(true)
    }

    /// Writes defaults (or any deliberate reset) without merging old keys.
    pub fn save_fresh(&mut self) -> std::io::Result<()> {
        self.write(false)
    }

    fn write(&mut self, preserve_keys: bool) -> std::io::Result<()> {
        if preserve_keys {
            self.preserve_keys_from_disk();
        }
        let path = paths::config_file();
        paths::ensure_parent(&path)?;
        let text = serde_json::to_string_pretty(self).unwrap_or_default();
        let temporary = path.with_extension("json.tmp");
        {
            let mut file = fs::File::create(&temporary)?;
            // No fsync here: settings are saved on every checkbox click, and
            // forcing the disk on each one makes the UI stutter. The rename
            // below is atomic, so a crash never leaves a half-written file.
            file.write_all(text.as_bytes())?;
        }
        // Do not replace a good backup with a corrupt primary.
        let primary_is_valid = fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str::<Config>(&text).ok())
            .is_some();
        if primary_is_valid {
            let _ = fs::copy(&path, backup_path(&path));
        }
        fs::rename(&temporary, &path)
    }

    fn preserve_keys_from_disk(&mut self) {
        let path = paths::config_file();
        let Ok(text) = fs::read_to_string(&path) else {
            return;
        };
        let Ok(disk) = serde_json::from_str::<Config>(&text) else {
            return;
        };
        self.merge_keys_from(&disk);
    }

    /// Keeps key bindings that are already on disk when this in-memory copy
    /// has lost them. A different repository means old key IDs are meaningless.
    fn merge_keys_from(&mut self, disk: &Config) {
        if disk.repo != self.repo {
            return;
        }
        for rule in &mut self.rules {
            if !rule.key_id.is_empty() {
                continue;
            }
            if let Some(old) = disk.rules.iter().find(|old| old.id == rule.id) {
                if !old.key_id.is_empty() {
                    rule.key_id = old.key_id.clone();
                }
            }
        }
        if self.common_key_id.is_empty() {
            self.common_key_id = disk.common_key_id.clone();
        }
    }

    fn normalize(&mut self, migrate_legacy: bool) {
        self.repo = self.repo.trim_end_matches('/').to_string();

        // Migration: one global scope becomes one default rule. The legacy
        // fields are consumed here and dropped on the next save.
        if migrate_legacy && self.rules.is_empty() {
            let mut rule = BackupRule::new("default".to_string(), "Home".to_string());
            rule.enabled = true;
            rule.sources = std::mem::take(&mut self.sources);
            rule.excludes = std::mem::take(&mut self.excludes);
            rule.schedules[0].enabled = self.schedule_enabled;
            rule.schedules[0].mode = SCHEDULE_INTERVAL.to_string();
            rule.schedules[0].minutes = self.schedule_minutes;
            self.rules.push(rule);
        }
        self.sources.clear();
        self.excludes.clear();

        // Keep only valid, uniquely identified rules.
        let mut seen: Vec<String> = Vec::new();
        let mut next = 1u32;
        for rule in &mut self.rules {
            rule.normalize();
            if rule.id.is_empty() {
                rule.id = format!("r{next}");
                next += 1;
            }
            while rule.id.is_empty() || seen.contains(&rule.id) {
                rule.id = format!("r{next}");
                next += 1;
            }
            seen.push(rule.id.clone());
        }
        self.rules.retain(|rule| !rule.id.is_empty());

        self.keep_hourly = self.keep_hourly.clamp(1, 24 * 30);
        self.keep_daily = self.keep_daily.min(3650);
        self.keep_weekly = self.keep_weekly.min(520);
        self.max_snapshots = self.max_snapshots.min(100_000);
        self.window_width = if self.window_width == 0 {
            0
        } else {
            self.window_width.clamp(640, 100_000)
        };
        self.window_height = if self.window_height == 0 {
            0
        } else {
            self.window_height.clamp(480, 100_000)
        };
        self.lock_timeout_minutes = self.lock_timeout_minutes.min(7 * 24 * 60);
        if self.password_mode != PASSWORD_MODE_COMMON {
            self.password_mode = PASSWORD_MODE_PER_RULE.to_string();
        }
        self.common_key_id = self
            .common_key_id
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .collect();
        // In common mode every rule must point at the common key; otherwise
        // the lock panel says "no password yet" while Settings says the
        // common password is set. If only a rule key survives, adopt it as
        // the common key.
        if self.common_mode() {
            if self.common_key_id.is_empty() {
                if let Some(key) = self
                    .rules
                    .iter()
                    .find(|rule| !rule.key_id.is_empty())
                    .map(|rule| rule.key_id.clone())
                {
                    self.common_key_id = key;
                }
            }
            if !self.common_key_id.is_empty() {
                let common = self.common_key_id.clone();
                for rule in &mut self.rules {
                    rule.key_id = common.clone();
                }
            }
        }
    }

    pub fn rule(&self, id: &str) -> Option<&BackupRule> {
        self.rules.iter().find(|rule| rule.id == id)
    }

    pub fn rule_mut(&mut self, id: &str) -> Option<&mut BackupRule> {
        self.rules.iter_mut().find(|rule| rule.id == id)
    }

    fn next_rule_id(&self) -> String {
        let mut number = self.rules.len() + 1;
        loop {
            let candidate = format!("r{number}");
            if !self.rules.iter().any(|rule| rule.id == candidate) {
                return candidate;
            }
            number += 1;
        }
    }

    pub fn add_rule(&mut self, name: String) -> String {
        let id = self.next_rule_id();
        let mut rule = BackupRule::new(id.clone(), name);
        rule.schedules[0].enabled = false;
        // In common-password mode a new rule joins the existing common key
        // immediately, so opening it asks for the same password.
        if self.common_mode() {
            if let Some(common) = self.common_key_id() {
                rule.key_id = common.to_string();
            }
        }
        self.rules.push(rule);
        let _ = self.save();
        id
    }

    pub fn common_mode(&self) -> bool {
        self.password_mode == PASSWORD_MODE_COMMON
    }

    pub fn common_key_id(&self) -> Option<&str> {
        if self.common_key_id.is_empty() {
            None
        } else {
            Some(&self.common_key_id)
        }
    }

    pub fn set_password_mode(&mut self, mode: &str) {
        self.password_mode = if mode == PASSWORD_MODE_COMMON {
            PASSWORD_MODE_COMMON.to_string()
        } else {
            PASSWORD_MODE_PER_RULE.to_string()
        };
        let _ = self.save();
    }

    /// Makes every rule use the same rustic key as its viewing password.
    pub fn bind_common_key(&mut self, key_id: String) {
        let key_id: String = key_id
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .collect();
        self.common_key_id = key_id.clone();
        for rule in &mut self.rules {
            rule.key_id = key_id.clone();
        }
        let _ = self.save();
    }

    pub fn remove_rule(&mut self, id: &str) {
        self.rules.retain(|rule| rule.id != id);
        let _ = self.save();
    }

    pub fn set_rule_name(&mut self, id: &str, name: String) {
        if let Some(rule) = self.rule_mut(id) {
            rule.name = name.trim().to_string();
            let _ = self.save();
        }
    }

    pub fn set_rule_one_file_system(&mut self, id: &str, enabled: bool) {
        if let Some(rule) = self.rule_mut(id) {
            rule.one_file_system = enabled;
            let _ = self.save();
        }
    }

    pub fn set_rule_exclude_larger(&mut self, id: &str, size: String) {
        if let Some(rule) = self.rule_mut(id) {
            rule.exclude_larger = size.trim().to_string();
            let _ = self.save();
        }
    }

    pub fn set_rule_enabled(&mut self, id: &str, enabled: bool) {
        if let Some(rule) = self.rule_mut(id) {
            rule.enabled = enabled;
            let _ = self.save();
        }
    }

    /// Binds a rustic key to a rule after its password was created or changed.
    pub fn set_rule_key_id(&mut self, id: &str, key_id: String) {
        if let Some(rule) = self.rule_mut(id) {
            rule.key_id = key_id
                .chars()
                .filter(|c| c.is_ascii_alphanumeric())
                .collect();
            let _ = self.save();
        }
    }

    /// Changes the repository folder. Keys belong to one repository, so every
    /// rule loses its key binding and the caller must remove the credentials.
    pub fn set_repo(&mut self, repo: String) {
        let repo = repo.trim_end_matches('/').to_string();
        if repo == self.repo {
            return;
        }
        self.repo_fingerprint.clear();
        self.repo = repo;
        self.common_key_id.clear();
        for rule in &mut self.rules {
            rule.key_id.clear();
        }
        let _ = self.save();
    }

    pub fn set_lock_timeout_minutes(&mut self, minutes: u32) {
        self.lock_timeout_minutes = minutes.min(7 * 24 * 60);
        let _ = self.save();
    }

    pub fn add_rule_source(&mut self, id: &str, path: String) {
        let path = path.trim().to_string();
        if path.is_empty() {
            return;
        }
        if let Some(rule) = self.rule_mut(id) {
            if !rule.sources.contains(&path) {
                rule.sources.push(path);
                let _ = self.save();
            }
        }
    }

    pub fn remove_rule_source(&mut self, id: &str, index: usize) {
        if let Some(rule) = self.rule_mut(id) {
            if index < rule.sources.len() {
                rule.sources.remove(index);
                let _ = self.save();
            }
        }
    }

    /// Adds an excluded folder or a glob pattern such as `*.log`,
    /// `node_modules` or `~/.cache/**`.
    pub fn add_rule_exclude(&mut self, id: &str, pattern: String) {
        let pattern = pattern.trim().to_string();
        if pattern.is_empty() {
            return;
        }
        if let Some(rule) = self.rule_mut(id) {
            if !rule.excludes.contains(&pattern) {
                rule.excludes.push(pattern);
                let _ = self.save();
            }
        }
    }

    /// Adds the cache/index paths that are never useful in a backup. Returns
    /// how many new exclusions were actually added.
    pub fn add_recommended_excludes(&mut self, id: &str) -> i32 {
        let recommended = recommended_excludes();
        let Some(rule) = self.rule_mut(id) else {
            return 0;
        };
        let mut added = 0;
        for path in recommended {
            if !rule.excludes.contains(&path) {
                rule.excludes.push(path);
                added += 1;
            }
        }
        if added > 0 {
            let _ = self.save();
        }
        added
    }

    pub fn remove_rule_exclude(&mut self, id: &str, index: usize) {
        if let Some(rule) = self.rule_mut(id) {
            if index < rule.excludes.len() {
                rule.excludes.remove(index);
                let _ = self.save();
            }
        }
    }

    /// Enables or disables one schedule entry.
    pub fn set_rule_schedule_enabled(&mut self, id: &str, index: usize, enabled: bool) {
        if let Some(rule) = self.rule_mut(id) {
            if let Some(schedule) = rule.schedule_mut(index) {
                schedule.enabled = enabled;
                let _ = self.save();
            }
        }
    }

    /// The rule-level "Automatic" switch: enables or disables every schedule.
    pub fn set_rule_schedules_enabled(&mut self, id: &str, enabled: bool) {
        if let Some(rule) = self.rule_mut(id) {
            if rule.schedules.is_empty() {
                rule.schedules.push(RuleSchedule::default());
            }
            for schedule in &mut rule.schedules {
                schedule.enabled = enabled;
            }
            let _ = self.save();
        }
    }

    /// Adds another schedule, starting as a copy of the last one. The user can
    /// change the days and times without re-entering the common options.
    pub fn add_rule_schedule(&mut self, id: &str) -> i32 {
        if let Some(rule) = self.rule_mut(id) {
            let mut schedule = rule.schedules.last().cloned().unwrap_or_default();
            schedule.enabled = true;
            rule.schedules.push(schedule);
            let index = rule.schedules.len().saturating_sub(1);
            let _ = self.save();
            index as i32
        } else {
            -1
        }
    }

    /// Removes one schedule. The last entry is reset to a disabled default so
    /// the editor always has something to show.
    pub fn remove_rule_schedule(&mut self, id: &str, index: usize) {
        if let Some(rule) = self.rule_mut(id) {
            if index >= rule.schedules.len() {
                return;
            }
            if rule.schedules.len() > 1 {
                rule.schedules.remove(index);
            } else {
                rule.schedules[0] = RuleSchedule::default();
            }
            let _ = self.save();
        }
    }

    /// Creates a copy of a rule with a new ID. Sources, exclusions, options and
    /// schedules are copied; the password/credential is not, unless the app is
    /// in common-password mode.
    pub fn duplicate_rule(&mut self, id: &str, name: String) -> String {
        let Some(source) = self.rule(id).cloned() else {
            return String::new();
        };
        let new_id = self.next_rule_id();
        let mut copy = source;
        copy.id = new_id.clone();
        copy.name = name.trim().to_string();
        copy.key_id = if self.common_mode() {
            self.common_key_id.clone()
        } else {
            String::new()
        };
        copy.legacy_schedule = None;
        self.rules.push(copy);
        let _ = self.save();
        new_id
    }

    /// Changes the repeat selector of one schedule: `interval`, `daily`,
    /// `weekdays`, `weekends`, `custom` or `monthly`.
    pub fn set_rule_repeat(&mut self, id: &str, index: usize, repeat: &str) {
        if let Some(rule) = self.rule_mut(id) {
            if let Some(schedule) = rule.schedule_mut(index) {
                match repeat {
                    "interval" => {
                        schedule.mode = SCHEDULE_INTERVAL.to_string();
                    }
                    "daily" => {
                        schedule.mode = SCHEDULE_CALENDAR.to_string();
                        schedule.days = DAYS_EVERY.to_string();
                    }
                    "weekdays" => {
                        schedule.mode = SCHEDULE_CALENDAR.to_string();
                        schedule.days = DAYS_WEEKDAYS.to_string();
                    }
                    "weekends" => {
                        schedule.mode = SCHEDULE_CALENDAR.to_string();
                        schedule.days = DAYS_WEEKENDS.to_string();
                    }
                    "custom" => {
                        schedule.mode = SCHEDULE_CALENDAR.to_string();
                        schedule.days = DAYS_CUSTOM.to_string();
                        if schedule.weekdays.is_empty() {
                            schedule.weekdays = default_weekdays();
                        }
                    }
                    "monthly" => {
                        schedule.mode = SCHEDULE_CALENDAR.to_string();
                        schedule.days = DAYS_MONTHLY.to_string();
                        if schedule.monthdays.is_empty() {
                            schedule.monthdays = default_monthdays();
                        }
                    }
                    _ => return,
                }
                let _ = self.save();
            }
        }
    }

    pub fn set_rule_schedule_minutes(&mut self, id: &str, index: usize, minutes: i32) {
        if let Some(rule) = self.rule_mut(id) {
            if let Some(schedule) = rule.schedule_mut(index) {
                schedule.minutes = (minutes.max(5) as u32).min(365 * 24 * 60);
                let _ = self.save();
            }
        }
    }

    /// Adds one clock time to a calendar schedule. Duplicates are ignored and
    /// the list stays sorted.
    pub fn add_rule_schedule_time(&mut self, id: &str, index: usize, time: String) {
        let Some((hours, minutes)) = parse_time(&time) else {
            return;
        };
        let normalized = format!("{hours:02}:{minutes:02}");
        if let Some(rule) = self.rule_mut(id) {
            if let Some(schedule) = rule.schedule_mut(index) {
                if schedule.times.contains(&normalized) {
                    return;
                }
                schedule.mode = SCHEDULE_CALENDAR.to_string();
                schedule.times.push(normalized);
                schedule.times.sort();
                schedule.times.truncate(24);
                let _ = self.save();
            }
        }
    }

    /// Removes one time. The last remaining time is kept: a calendar schedule
    /// without a time would never run.
    pub fn remove_rule_schedule_time(&mut self, id: &str, index: usize, time_index: usize) {
        if let Some(rule) = self.rule_mut(id) {
            if let Some(schedule) = rule.schedule_mut(index) {
                if schedule.times.len() > 1 && time_index < schedule.times.len() {
                    schedule.times.remove(time_index);
                    let _ = self.save();
                }
            }
        }
    }

    pub fn set_rule_weekday(&mut self, id: &str, index: usize, day: i32, enabled: bool) {
        if !(1..=7).contains(&day) {
            return;
        }
        if let Some(rule) = self.rule_mut(id) {
            if let Some(schedule) = rule.schedule_mut(index) {
                schedule.mode = SCHEDULE_CALENDAR.to_string();
                schedule.days = DAYS_CUSTOM.to_string();
                let day = day as u32;
                schedule.weekdays.retain(|known| *known != day);
                if enabled {
                    schedule.weekdays.push(day);
                }
                // A weekly rule needs at least one day; re-check the last one
                // instead of writing an empty OnCalendar= line.
                if schedule.weekdays.is_empty() {
                    schedule.weekdays.push(day);
                }
                schedule.weekdays.sort_unstable();
                let _ = self.save();
            }
        }
    }

    /// Adds an explicit day of the month (1 … 31) and switches the monthly
    /// pattern back from "every N days" to the picked list.
    pub fn add_rule_monthday(&mut self, id: &str, index: usize, day: i32) {
        if !(1..=31).contains(&day) {
            return;
        }
        if let Some(rule) = self.rule_mut(id) {
            if let Some(schedule) = rule.schedule_mut(index) {
                schedule.mode = SCHEDULE_CALENDAR.to_string();
                schedule.days = DAYS_MONTHLY.to_string();
                schedule.monthday_step = 1;
                let day = day as u32;
                if !schedule.monthdays.contains(&day) {
                    schedule.monthdays.push(day);
                    schedule.monthdays.sort_unstable();
                    let _ = self.save();
                }
            }
        }
    }

    /// Removes a picked day of the month. The last one is kept.
    pub fn remove_rule_monthday(&mut self, id: &str, index: usize, day_index: usize) {
        if let Some(rule) = self.rule_mut(id) {
            if let Some(schedule) = rule.schedule_mut(index) {
                if schedule.monthdays.len() > 1 && day_index < schedule.monthdays.len() {
                    schedule.monthdays.remove(day_index);
                    let _ = self.save();
                }
            }
        }
    }

    /// `3` means the 1st, 4th, 7th, … day of every month; `1` restores the
    /// explicit `monthdays` list.
    pub fn set_rule_monthday_step(&mut self, id: &str, index: usize, step: i32) {
        if let Some(rule) = self.rule_mut(id) {
            if let Some(schedule) = rule.schedule_mut(index) {
                schedule.mode = SCHEDULE_CALENDAR.to_string();
                schedule.days = DAYS_MONTHLY.to_string();
                schedule.monthday_step = (step.max(1) as u32).min(31);
                if schedule.monthday_step == 1 && schedule.monthdays.is_empty() {
                    schedule.monthdays = default_monthdays();
                }
                let _ = self.save();
            }
        }
    }

    pub fn set_rule_schedule_delay(&mut self, id: &str, index: usize, minutes: i32) {
        if let Some(rule) = self.rule_mut(id) {
            if let Some(schedule) = rule.schedule_mut(index) {
                schedule.delay_minutes = (minutes.max(0) as u32).min(120);
                let _ = self.save();
            }
        }
    }

    pub fn set_rule_schedule_catch_up(&mut self, id: &str, index: usize, enabled: bool) {
        if let Some(rule) = self.rule_mut(id) {
            if let Some(schedule) = rule.schedule_mut(index) {
                schedule.catch_up = enabled;
                let _ = self.save();
            }
        }
    }

    /// Rule-level: the shared systemd service waits for mains power.
    pub fn set_rule_only_on_ac(&mut self, id: &str, enabled: bool) {
        if let Some(rule) = self.rule_mut(id) {
            rule.only_on_ac = enabled;
            let _ = self.save();
        }
    }

    /// Sources that still exist, used by every backup so that a missing folder
    /// (an unmounted disk, a removed directory) is skipped with a warning
    /// instead of failing the run.
    pub fn existing_sources(rule: &BackupRule) -> (Vec<String>, Vec<String>) {
        let mut existing = Vec::new();
        let mut missing = Vec::new();
        for source in &rule.sources {
            if std::path::Path::new(source).exists() {
                existing.push(source.clone());
            } else {
                missing.push(source.clone());
            }
        }
        (existing, missing)
    }

    /// Exclusion patterns as `rustic --glob` arguments. `~/…` is expanded to
    /// the home directory, a leading `!` is removed (the caller adds the
    /// negation itself) and everything else is passed through as a glob.
    pub fn expanded_excludes(rule: &BackupRule) -> Vec<String> {
        let home = paths::home();
        rule.excludes
            .iter()
            .filter_map(|pattern| {
                let pattern = pattern.trim();
                let pattern = pattern.strip_prefix('!').unwrap_or(pattern);
                if pattern.is_empty() {
                    return None;
                }
                if pattern == "~" {
                    return Some(home.to_string_lossy().into_owned());
                }
                if let Some(rest) = pattern.strip_prefix("~/") {
                    return Some(home.join(rest).to_string_lossy().into_owned());
                }
                Some(pattern.to_string())
            })
            .collect()
    }
}

/// Generates a random repository password. It is used when a backup has to
/// initialize a repository without asking the user: the generated key is saved
/// as a systemd credential and can later be replaced by a per-rule viewing
/// password.
pub fn generate_password() -> String {
    let mut bytes = [0u8; 32];
    use std::io::Read;
    let filled = fs::File::open("/dev/urandom")
        .and_then(|mut file| file.read_exact(&mut bytes))
        .is_ok();
    if !filled {
        // /dev/urandom is always available on Linux; this is only a last
        // resort so a backup is not blocked by an unusual sandbox.
        let seed = format!(
            "{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|elapsed| elapsed.as_nanos())
                .unwrap_or(0)
        );
        for (index, byte) in bytes.iter_mut().enumerate() {
            *byte = seed.as_bytes()[index % seed.len()];
        }
    }
    let alphabet = b"abcdefghijkmnopqrstuvwxyzABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    bytes
        .iter()
        .map(|byte| alphabet[(*byte as usize) % alphabet.len()] as char)
        .collect()
}

/// "auto" follows the system locale; only languages with a compiled
/// translation are allowed, everything else falls back to English.
pub fn resolve_language(requested: &str) -> String {
    if requested == "en" || requested == "ru" {
        return requested.to_string();
    }
    let locale = std::env::var("LC_ALL")
        .or_else(|_| std::env::var("LC_MESSAGES"))
        .or_else(|_| std::env::var("LANG"))
        .unwrap_or_default();
    let code = locale.get(..2).unwrap_or("").to_lowercase();
    if code == "ru" {
        "ru".to_string()
    } else {
        "en".to_string()
    }
}

fn backup_path(path: &Path) -> PathBuf {
    path.with_extension("json.bak")
}

fn read_backup(path: &Path) -> Option<Config> {
    let text = fs::read_to_string(backup_path(path)).ok()?;
    let mut config = serde_json::from_str::<Config>(&text).ok()?;
    config.normalize(false);
    Some(config)
}

/// Returns the source that contains the repository, if any. Backing up the
/// repository into itself grows without bound, so the caller must exclude it.
pub fn repository_inside_source(rule: &BackupRule, repo: &str) -> Option<String> {
    let repo = fs::canonicalize(repo).unwrap_or_else(|_| PathBuf::from(repo));
    for source in &rule.sources {
        let source_path = fs::canonicalize(source).unwrap_or_else(|_| PathBuf::from(source));
        if repo == source_path || repo.starts_with(&source_path) {
            return Some(source.clone());
        }
    }
    None
}

/// Exclusion patterns for one run, with the repository folder added when the
/// repository lives inside one of the rule's sources. The second value is a
/// warning for the job result.
pub fn effective_excludes(rule: &BackupRule, repo: &str) -> (Vec<String>, Option<String>) {
    let mut patterns = Config::expanded_excludes(rule);
    let warning = repository_inside_source(rule, repo).map(|source| {
        if !patterns.iter().any(|pattern| pattern == repo) {
            patterns.push(repo.to_string());
        }
        format!("the repository is inside the source {source}; it was excluded")
    });
    (patterns, warning)
}

/// A stable fingerprint of the repository's encrypted `config` file. The file
/// itself cannot be parsed without the key, but its bytes identify the
/// repository well enough to notice a missing or swapped drive.
pub fn repository_fingerprint(path: &Path) -> Option<String> {
    let bytes = fs::read(path.join("config")).ok()?;
    // FNV-1a; this is an identity check, not a security boundary.
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in bytes {
        hash ^= byte as u64;
        hash = hash.wrapping_mul(0x100_0000_01b3);
    }
    Some(format!("{hash:016x}"))
}

/// Remembers a freshly initialized repository so a later missing path is
/// treated as an error instead of a new repository.
pub fn remember_repository_fingerprint(repo_path: &str) {
    let Some(fingerprint) = repository_fingerprint(Path::new(repo_path)) else {
        return;
    };
    let mut config = Config::load();
    if config.repo != repo_path || config.repo_fingerprint == fingerprint {
        return;
    }
    config.repo_fingerprint = fingerprint;
    if let Err(error) = config.save() {
        crate::logln(&format!(
            "config: cannot remember the repository fingerprint: {error}"
        ));
    }
}

/// Stores the result of a repository integrity check without clobbering
/// settings changed by the GUI while the check was running: the current file
/// is re-read, only the check fields are replaced, and it is saved atomically.
pub fn record_repository_check(ok: bool, detail: &str) {
    let mut config = Config::load();
    config.last_check = chrono::Local::now().to_rfc3339();
    config.last_check_ok = ok;
    config.last_check_detail = detail.chars().take(500).collect();
    if let Err(error) = config.save() {
        crate::logln(&format!("config: cannot save the repository check result: {error}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Config {
        let mut config: Config = serde_json::from_str(text).expect("valid config");
        let has_rules = serde_json::from_str::<serde_json::Value>(text)
            .map(|value| value.get("rules").is_some())
            .unwrap_or(false);
        config.normalize(!has_rules);
        config
    }

    fn repo_scratch(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "kustos-repo-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        path
    }

    #[test]
    fn backup_options_round_trip() {
        let mut rule = BackupRule::new("r1".into(), "R".into());
        rule.one_file_system = true;
        rule.exclude_larger = " 2G ".into();
        rule.normalize();
        assert!(rule.one_file_system);
        assert_eq!(rule.exclude_larger, "2G");

        let text = serde_json::to_string(&rule).unwrap();
        let loaded: BackupRule = serde_json::from_str(&text).unwrap();
        assert!(loaded.one_file_system);
        assert_eq!(loaded.exclude_larger, "2G");
    }

    #[test]
    fn recommended_excludes_are_added_once() {
        let mut config = Config::default();
        assert!(config.rules[0]
            .excludes
            .iter()
            .any(|path| path.ends_with("baloo")));
        config.rules[0].excludes.clear();
        let id = config.rules[0].id.clone();
        let added = config.add_recommended_excludes(&id);
        assert_eq!(added, recommended_excludes().len() as i32);
        assert_eq!(config.add_recommended_excludes(&id), 0);
        for path in recommended_excludes() {
            assert!(config.rules[0].excludes.contains(&path));
        }
    }

    #[test]
    fn a_repository_inside_a_source_is_detected() {
        let root = repo_scratch("inside");
        let source = root.join("source");
        let repo = source.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let mut rule = BackupRule::new("r".into(), "R".into());
        rule.sources = vec![source.to_string_lossy().into_owned()];

        assert_eq!(
            repository_inside_source(&rule, &repo.to_string_lossy()),
            Some(source.to_string_lossy().into_owned())
        );

        let outside = root.join("other");
        std::fs::create_dir_all(&outside).unwrap();
        assert!(repository_inside_source(&rule, &outside.to_string_lossy()).is_none());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_vanished_repository_is_not_reinitialized() {
        let path = repo_scratch("guard");
        let mut config = Config::default();
        config.repo = path.to_string_lossy().into_owned();
        config.repo_fingerprint = "abc123".into();

        // The drive is gone: do not treat the missing path as a new repo.
        assert!(config.verify_repository().is_err());
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(path.join("config"), r#"{"id":"abc123"}"#).unwrap();
        config.repo_fingerprint = repository_fingerprint(&path).unwrap();
        assert!(config.verify_repository().is_ok());

        // A different repository at the same path is refused too.
        std::fs::write(path.join("config"), r#"{"id":"other"}"#).unwrap();
        assert!(config.verify_repository().is_err());

        // Without a remembered fingerprint, a non-empty folder is not
        // initialized either.
        config.repo_fingerprint.clear();
        std::fs::remove_file(path.join("config")).unwrap();
        std::fs::write(path.join("stray"), b"x").unwrap();
        assert!(config.verify_repository().is_err());

        let _ = std::fs::remove_dir_all(path);
    }

    #[test]
    fn changing_the_repository_forgets_the_remembered_fingerprint() {
        let mut config = Config::default();
        config.repo_fingerprint = "abc123".into();
        let same = config.repo.clone();
        config.set_repo(same);
        assert_eq!(config.repo_fingerprint, "abc123");

        config.set_repo("/tmp/kustos-other-repo".into());
        assert!(config.repo_fingerprint.is_empty());
    }

    #[test]
    fn legacy_scope_becomes_one_rule() {
        let config = parse(
            r#"{
                "repo": "/tmp/repo",
                "sources": ["/home/u/a", "/home/u/b"],
                "excludes": ["/home/u/a/cache"],
                "language": "en",
                "notifications": true,
                "schedule_enabled": true,
                "schedule_minutes": 90,
                "keep_hourly": 24,
                "keep_daily": 30,
                "keep_weekly": 12
            }"#,
        );
        assert_eq!(config.rules.len(), 1);
        let rule = &config.rules[0];
        assert_eq!(rule.id, "default");
        assert_eq!(rule.sources, ["/home/u/a", "/home/u/b"]);
        assert_eq!(rule.excludes, ["/home/u/a/cache"]);
        assert!(rule.schedules[0].enabled);
        assert_eq!(rule.schedules[0].minutes, 90);
        assert_eq!(rule.schedules[0].mode, SCHEDULE_INTERVAL);
    }

    #[test]
    fn rules_round_trip_without_legacy_fields() {
        let mut config = Config::default();
        let mut rule = BackupRule::new("work".to_string(), "Work".to_string());
        rule.sources = vec!["/home/u/work".to_string()];
        rule.excludes = vec!["*.tmp".to_string()];
        rule.schedules[0].mode = SCHEDULE_CALENDAR.to_string();
        rule.schedules[0].days = DAYS_CUSTOM.to_string();
        rule.schedules[0].times = vec!["7:5".to_string()];
        rule.schedules[0].weekdays = vec![7, 1, 1];
        config.rules.push(rule);
        config.normalize(false);

        let text = serde_json::to_string(&config).unwrap();
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert!(value.get("sources").is_none());
        assert!(value.get("schedule_enabled").is_none());
        assert!(value.get("rules").is_some());
        assert!(value["rules"][0].get("sources").is_some());
        let loaded = parse(&text);
        let rule = loaded.rules.last().unwrap();
        assert_eq!(rule.name, "Work");
        assert_eq!(rule.sources, ["/home/u/work"]);
        assert_eq!(rule.schedules[0].mode, SCHEDULE_CALENDAR);
        assert_eq!(rule.schedules[0].days, DAYS_CUSTOM);
        assert_eq!(rule.schedules[0].times, ["07:05"]);
        assert_eq!(rule.schedules[0].weekdays, [1, 7]);
    }

    #[test]
    fn legacy_daily_and_weekly_modes_are_migrated() {
        let config = parse(
            r#"{
                "repo": "/tmp/repo",
                "rules": [{
                    "id": "r1",
                    "name": "R",
                    "schedule": {
                        "enabled": true,
                        "mode": "weekly",
                        "time": "7:5",
                        "weekdays": [7, 1, 1, 5]
                    }
                }],
                "language": "en",
                "notifications": true,
                "keep_hourly": 24,
                "keep_daily": 30,
                "keep_weekly": 12
            }"#,
        );
        let schedule = &config.rules[0].schedules[0];
        assert_eq!(schedule.mode, SCHEDULE_CALENDAR);
        assert_eq!(schedule.days, DAYS_CUSTOM);
        assert_eq!(schedule.times, ["07:05"]);
        assert_eq!(schedule.weekdays, [1, 5, 7]);

        let text = serde_json::to_string(&config).unwrap();
        assert!(!text.contains("\"time\""));
        assert!(text.contains("\"times\""));
    }

    #[test]
    fn times_are_sorted_deduplicated_and_validated() {
        let mut rule = BackupRule::new("r".into(), "R".into());
        rule.schedules[0].mode = SCHEDULE_CALENDAR.to_string();
        rule.schedules[0].times = vec![
            "18:00".into(),
            "2:0".into(),
            "18:00".into(),
            "25:00".into(),
            "bad".into(),
        ];
        rule.normalize();
        assert_eq!(rule.schedules[0].times, ["02:00", "18:00"]);
        assert!(rule.schedules[0].catch_up);
        assert!(!rule.only_on_ac);
    }

    #[test]
    fn repeat_selector_updates_the_day_fields() {
        let mut config = Config::default();
        let id = config.rules[0].id.clone();
        config.set_rule_repeat(&id, 0, "weekdays");
        assert_eq!(config.rules[0].schedules[0].mode, SCHEDULE_CALENDAR);
        assert_eq!(config.rules[0].schedules[0].days, DAYS_WEEKDAYS);

        config.set_rule_repeat(&id, 0, "monthly");
        assert_eq!(config.rules[0].schedules[0].days, DAYS_MONTHLY);
        assert_eq!(config.rules[0].schedules[0].monthdays, [1]);

        config.set_rule_repeat(&id, 0, "interval");
        assert_eq!(config.rules[0].schedules[0].mode, SCHEDULE_INTERVAL);
        assert_eq!(config.rules[0].schedules[0].repeat(), "interval");
    }

    #[test]
    fn schedule_times_and_month_days_stay_consistent() {
        let mut config = Config::default();
        let id = config.rules[0].id.clone();
        config.set_rule_repeat(&id, 0, "daily");
        config.add_rule_schedule_time(&id, 0, "18:00".into());
        config.add_rule_schedule_time(&id, 0, "2:00".into());
        config.add_rule_schedule_time(&id, 0, "18:00".into());
        config.add_rule_schedule_time(&id, 0, "not a time".into());
        assert_eq!(config.rules[0].schedules[0].times, ["02:00", "03:00", "18:00"]);

        config.remove_rule_schedule_time(&id, 0, 0);
        assert_eq!(config.rules[0].schedules[0].times, ["03:00", "18:00"]);
        config.remove_rule_schedule_time(&id, 0, 0);
        assert_eq!(config.rules[0].schedules[0].times, ["18:00"]);
        config.remove_rule_schedule_time(&id, 0, 0);
        assert_eq!(config.rules[0].schedules[0].times, ["18:00"]);

        config.add_rule_monthday(&id, 0, 15);
        config.add_rule_monthday(&id, 0, 1);
        config.add_rule_monthday(&id, 0, 15);
        assert_eq!(config.rules[0].schedules[0].monthdays, [1, 15]);
        config.remove_rule_monthday(&id, 0, 0);
        assert_eq!(config.rules[0].schedules[0].monthdays, [15]);
        config.remove_rule_monthday(&id, 0, 0);
        assert_eq!(config.rules[0].schedules[0].monthdays, [15]);
    }

    #[test]
    fn stale_after_follows_the_largest_gap() {
        let mut rule = BackupRule::new("r".into(), "R".into());
        rule.schedules[0].enabled = true;
        rule.schedules[0].mode = SCHEDULE_INTERVAL.to_string();
        rule.schedules[0].minutes = 60;
        assert_eq!(rule.stale_after_seconds(), 2 * 3600);

        rule.schedules[0].mode = SCHEDULE_CALENDAR.to_string();
        rule.schedules[0].days = DAYS_WEEKDAYS.to_string();
        assert_eq!(rule.stale_after_seconds(), 4 * 86400);

        rule.schedules[0].days = DAYS_CUSTOM.to_string();
        rule.schedules[0].weekdays = vec![3, 6];
        assert_eq!(rule.stale_after_seconds(), 5 * 86400);

        rule.schedules[0].days = DAYS_MONTHLY.to_string();
        rule.schedules[0].monthday_step = 3;
        assert_eq!(rule.stale_after_seconds(), 7 * 86400);

        // A rule on the 31st has a two-month gap whenever February has no
        // 31st; it must not be marked stale in between.
        rule.schedules[0].monthday_step = 1;
        rule.schedules[0].monthdays = vec![31];
        assert!(rule.stale_after_seconds() > 60 * 86400);

        rule.schedules[0].monthdays = vec![1];
        assert!(rule.stale_after_seconds() < 40 * 86400);
    }

    #[test]
    fn monthday_step_survives_a_round_trip() {
        let mut config = Config::default();
        let id = config.rules[0].id.clone();
        config.set_rule_monthday_step(&id, 0, 3);
        let text = serde_json::to_string(&config).unwrap();
        let loaded = parse(&text);
        assert_eq!(loaded.rules[0].schedules[0].days, DAYS_MONTHLY);
        assert_eq!(loaded.rules[0].schedules[0].monthday_step, 3);

        // Going back to a fixed day must not leave an empty day list (which
        // would silently become "every day").
        config.rules[0].schedules[0].monthdays.clear();
        config.set_rule_monthday_step(&id, 0, 1);
        assert_eq!(config.rules[0].schedules[0].monthdays, [1]);
    }

    #[test]
    fn multiple_schedules_round_trip() {
        let mut config = Config::default();
        let id = config.rules[0].id.clone();
        config.set_rule_schedules_enabled(&id, true);
        config.set_rule_repeat(&id, 0, "weekdays");
        config.add_rule_schedule_time(&id, 0, "18:00".into());
        let second = config.add_rule_schedule(&id);
        assert_eq!(second, 1);
        config.set_rule_repeat(&id, 1, "weekends");
        config.rules[0].schedules[1].times.clear();
        config.add_rule_schedule_time(&id, 1, "12:00".into());

        assert_eq!(config.rules[0].schedules.len(), 2);
        assert!(config.rules[0].schedules[0].enabled);
        assert!(config.rules[0].schedules[1].enabled);
        assert_eq!(config.rules[0].schedules[1].days, DAYS_WEEKENDS);

        let text = serde_json::to_string(&config).unwrap();
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert!(value["rules"][0].get("schedules").is_some());
        assert!(value["rules"][0].get("schedule").is_none());
        let loaded = parse(&text);
        assert_eq!(loaded.rules[0].schedules.len(), 2);
        assert_eq!(loaded.rules[0].schedules[0].times, ["03:00", "18:00"]);
        assert_eq!(loaded.rules[0].schedules[1].times, ["12:00"]);
        assert_eq!(loaded.rules[0].schedules[1].days, DAYS_WEEKENDS);
    }

    #[test]
    fn schedules_can_be_toggled_together() {
        let mut config = Config::default();
        let id = config.rules[0].id.clone();
        config.add_rule_schedule(&id);
        assert_eq!(config.rules[0].schedules.len(), 2);

        config.set_rule_schedules_enabled(&id, true);
        assert!(config.rules[0].has_enabled_schedule());
        assert!(config.rules[0].schedules.iter().all(|schedule| schedule.enabled));

        config.set_rule_schedules_enabled(&id, false);
        assert!(!config.rules[0].has_enabled_schedule());
        assert!(config.rules[0].schedules.iter().all(|schedule| !schedule.enabled));
    }

    #[test]
    fn the_last_schedule_is_reset_instead_of_removed() {
        let mut config = Config::default();
        let id = config.rules[0].id.clone();
        config.remove_rule_schedule(&id, 0);
        assert_eq!(config.rules[0].schedules.len(), 1);
        assert!(!config.rules[0].schedules[0].enabled);
    }

    #[test]
    fn duplicate_rule_copies_the_configuration() {
        let mut config = Config::default();
        let id = config.rules[0].id.clone();
        config.rules[0].sources.clear();
        config.add_rule_source(&id, "/home/u/work".into());
        config.add_rule_schedule(&id);
        config.set_rule_only_on_ac(&id, true);
        config.rules[0].key_id = "deadbeef".into();

        let copy_id = config.duplicate_rule(&id, "Copy".into());
        assert_ne!(copy_id, id);
        let copy = config.rule(&copy_id).unwrap();
        assert_eq!(copy.name, "Copy");
        assert_eq!(copy.sources, ["/home/u/work"]);
        assert_eq!(copy.schedules.len(), 2);
        assert!(copy.only_on_ac);
        assert_eq!(config.rules.len(), 2);
    }

    #[test]
    fn duplicate_rule_keeps_the_common_key() {
        let mut config = Config::default();
        config.set_password_mode(PASSWORD_MODE_COMMON);
        config.bind_common_key("abc123".into());
        let id = config.rules[0].id.clone();
        let copy_id = config.duplicate_rule(&id, "Copy".into());
        assert_eq!(config.rule(&copy_id).unwrap().key_id, "abc123");
    }

    #[test]
    fn legacy_schedule_moves_ac_power_to_the_rule() {
        let config = parse(
            r#"{
                "repo": "/tmp/repo",
                "rules": [{
                    "id": "r1",
                    "name": "R",
                    "schedule": {
                        "enabled": true,
                        "mode": "daily",
                        "time": "03:00",
                        "only_on_ac": true
                    }
                }],
                "language": "en",
                "notifications": true,
                "keep_hourly": 24,
                "keep_daily": 30,
                "keep_weekly": 12
            }"#,
        );
        assert_eq!(config.rules[0].schedules.len(), 1);
        assert!(config.rules[0].only_on_ac);
        assert!(!config.rules[0].schedules[0].only_on_ac);
        let text = serde_json::to_string(&config).unwrap();
        assert!(text.contains("\"schedules\""));
        assert!(!text.contains("\"schedule\""));
    }

    #[test]
    fn rule_next_runs_are_the_union_of_its_schedules() {
        let mut rule = BackupRule::new("r".into(), "R".into());
        rule.schedules[0].enabled = true;
        rule.schedules[0].times = vec!["03:00".into()];
        rule.schedules[0].days = DAYS_EVERY.to_string();
        let mut second = rule.schedules[0].clone();
        second.times = vec!["15:00".into()];
        rule.schedules.push(second);
        let from = chrono::NaiveDate::from_ymd_opt(2026, 11, 22)
            .unwrap()
            .and_hms_opt(04, 0, 0)
            .unwrap();
        let runs = rule
            .schedules
            .iter()
            .flat_map(|schedule| schedule.next_runs_naive(from, 2))
            .collect::<Vec<_>>();
        let mut runs: Vec<String> = runs.iter().map(|run| run.to_string()).collect();
        runs.sort();
        assert_eq!(runs[0], "2026-11-22 15:00:00");
        assert_eq!(runs[1], "2026-11-23 03:00:00");
        assert!(rule.stale_after_seconds() <= 36 * 3600);
    }

    #[test]
    fn explicit_empty_rule_list_is_not_migrated() {
        let config = parse(
            r#"{
                "repo": "/tmp/repo",
                "rules": [],
                "language": "en",
                "notifications": true,
                "keep_hourly": 24,
                "keep_daily": 30,
                "keep_weekly": 12
            }"#,
        );
        assert!(config.rules.is_empty());
    }

    #[test]
    fn rule_ids_stay_unique() {
        let mut config = Config::default();
        config.rules.clear();
        config.rules.push(BackupRule::new("r2".to_string(), "Two".to_string()));
        config.rules.push(BackupRule::new(String::new(), "No id".to_string()));
        config.rules.push(BackupRule::new("r2".to_string(), "Duplicate".to_string()));
        config.normalize(false);
        let ids: Vec<&str> = config.rules.iter().map(|rule| rule.id.as_str()).collect();
        let unique: std::collections::HashSet<&&str> = ids.iter().collect();
        assert_eq!(ids.len(), unique.len());
        assert!(ids.iter().all(|id| !id.is_empty()));
        assert_eq!(ids[0], "r2");
        assert_eq!(config.next_rule_id(), "r4");
    }

    #[test]
    fn rule_key_ids_round_trip() {
        let mut config = Config::default();
        config.rules[0].key_id = "a1b2c3d4".to_string();
        let text = serde_json::to_string(&config).unwrap();
        let loaded = parse(&text);
        assert_eq!(loaded.rules[0].key_id, "a1b2c3d4");
        assert!(loaded.rules[0].has_password());
        assert!(!config.rules[0].key_id.is_empty());
    }

    #[test]
    fn changing_the_repository_forgets_key_bindings() {
        let mut config = Config::default();
        config.rules[0].key_id = "deadbeef".to_string();
        config.set_repo("/tmp/other-repo/".to_string());
        assert_eq!(config.repo, "/tmp/other-repo");
        assert!(config.rules[0].key_id.is_empty());
        assert!(!config.rules[0].has_password());
    }

    #[test]
    fn lock_timeout_defaults_and_is_capped() {
        let mut config = Config::default();
        assert_eq!(config.lock_timeout_minutes, 15);
        config.lock_timeout_minutes = u32::MAX;
        config.normalize(false);
        assert_eq!(config.lock_timeout_minutes, 7 * 24 * 60);
        config.set_lock_timeout_minutes(0);
        assert_eq!(config.lock_timeout_minutes, 0);
    }

    #[test]
    fn old_configs_get_a_lock_timeout() {
        let config = parse(
            r#"{
                "repo": "/tmp/repo",
                "rules": [],
                "language": "en",
                "notifications": true,
                "keep_hourly": 24,
                "keep_daily": 30,
                "keep_weekly": 12
            }"#,
        );
        assert_eq!(config.lock_timeout_minutes, 15);
        assert_eq!(config.max_snapshots, 100);
    }

    #[test]
    fn snapshot_count_limit_defaults_and_is_capped() {
        let mut config = Config::default();
        assert_eq!(config.max_snapshots, 100);
        config.max_snapshots = 0;
        config.normalize(false);
        assert_eq!(config.max_snapshots, 0);
        config.max_snapshots = u32::MAX;
        config.normalize(false);
        assert_eq!(config.max_snapshots, 100_000);
    }

    #[test]
    fn window_size_round_trips_and_is_clamped() {
        let mut config = Config::default();
        assert_eq!((config.window_width, config.window_height), (0, 0));

        config.window_width = 900;
        config.window_height = 700;
        let text = serde_json::to_string(&config).unwrap();
        let loaded = parse(&text);
        assert_eq!(
            (loaded.window_width, loaded.window_height),
            (900, 700)
        );

        config.window_width = 200;
        config.window_height = 100;
        config.normalize(false);
        assert_eq!((config.window_width, config.window_height), (640, 480));

        config.window_width = u32::MAX;
        config.window_height = u32::MAX;
        config.normalize(false);
        assert_eq!(
            (config.window_width, config.window_height),
            (100_000, 100_000)
        );
    }

    #[test]
    fn stale_config_does_not_lose_key_bindings() {
        let mut disk = Config::default();
        disk.repo = "/data/Backup/kustos".to_string();
        disk.common_key_id = "abc123".to_string();
        disk.rules[0].key_id = "abc123".to_string();

        let mut stale = Config::default();
        stale.repo = disk.repo.clone();
        stale.common_key_id.clear();
        stale.rules[0].key_id.clear();
        stale.merge_keys_from(&disk);

        assert_eq!(stale.common_key_id, "abc123");
        assert_eq!(stale.rules[0].key_id, "abc123");
    }

    #[test]
    fn common_mode_propagates_the_common_key_to_every_rule() {
        let mut config = Config::default();
        config.password_mode = PASSWORD_MODE_COMMON.to_string();
        config.common_key_id = "abc123".to_string();
        config.rules[0].key_id.clear();
        config.normalize(false);
        assert_eq!(config.rules[0].key_id, "abc123");
    }

    #[test]
    fn password_mode_and_common_key_round_trip() {
        let mut config = Config::default();
        assert_eq!(config.password_mode, PASSWORD_MODE_PER_RULE);
        assert!(!config.common_mode());
        assert!(config.common_key_id().is_none());

        config.rules.push(BackupRule::new("r2".into(), "Second".into()));
        config.set_password_mode(PASSWORD_MODE_COMMON);
        config.bind_common_key("a1b2c3d4".into());
        assert!(config.common_mode());
        assert_eq!(config.common_key_id(), Some("a1b2c3d4"));
        assert!(config.rules.iter().all(|rule| rule.key_id == "a1b2c3d4"));

        let added = config.add_rule("Third".into());
        let rule = config.rule(&added).unwrap();
        assert_eq!(rule.key_id, "a1b2c3d4");

        let text = serde_json::to_string(&config).unwrap();
        let loaded = parse(&text);
        assert_eq!(loaded.password_mode, PASSWORD_MODE_COMMON);
        assert_eq!(loaded.common_key_id, "a1b2c3d4");

        config.set_password_mode("something-else");
        assert_eq!(config.password_mode, PASSWORD_MODE_PER_RULE);
    }

    #[test]
    fn repository_check_fields_round_trip() {
        let config = Config {
            last_check: "2026-11-22T11:46:00+07:00".into(),
            last_check_ok: true,
            last_check_detail: "ok".into(),
            ..Config::default()
        };
        let loaded = parse(&serde_json::to_string(&config).unwrap());
        assert_eq!(loaded.last_check, config.last_check);
        assert!(loaded.last_check_ok);
        assert_eq!(loaded.last_check_detail, "ok");
    }

    #[test]
    fn changing_the_repository_clears_the_common_key() {
        let mut config = Config::default();
        config.set_password_mode(PASSWORD_MODE_COMMON);
        config.bind_common_key("deadbeef".into());
        config.set_repo("/tmp/other-repo".into());
        assert!(config.common_key_id().is_none());
        assert!(config.rules.iter().all(|rule| rule.key_id.is_empty()));
    }

    #[test]
    fn excludes_expand_home_and_strip_bang() {
        let mut rule = BackupRule::new("r".into(), "R".into());
        rule.excludes = vec![
            "~/cache".into(),
            "!*.log".into(),
            "node_modules".into(),
            "  ".into(),
        ];
        let patterns = Config::expanded_excludes(&rule);
        let home = paths::home();
        assert_eq!(patterns[0], home.join("cache").to_string_lossy());
        assert_eq!(patterns[1], "*.log");
        assert_eq!(patterns[2], "node_modules");
        assert_eq!(patterns.len(), 3);
    }
}
