// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 B612S <sem.alimov@inbox.ru>

//! One systemd user service per scheduled rule and one timer per enabled
//! schedule entry.
//!
//! The shared service runs `kustos --backup --rule <id> --quiet`, so the
//! application does the backup in its command-line mode even when the window
//! is closed. The rule's password is handed to it as a systemd credential
//! (`LoadCredentialEncrypted=`), not as a plain environment variable.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::config::{
    BackupRule, RuleSchedule, DAYS_CUSTOM, DAYS_EVERY, DAYS_MONTHLY, DAYS_WEEKDAYS,
    DAYS_WEEKENDS, SCHEDULE_CALENDAR, SCHEDULE_INTERVAL,
};
use crate::paths;

const UNIT_PREFIX: &str = "kustos-backup-";
const LEGACY_TEMPLATE: &str = "kustos-backup@.service";
const LEGACY_TIMER: &str = "kustos-backup.timer";
const LEGACY_SERVICE: &str = "kustos-backup.service";
const CREDENTIAL_NAME: &str = "kustos-password";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CredentialKind {
    /// Encrypted with the user's systemd credential key (`systemd-creds`).
    Encrypted,
    /// Fallback for systems without `systemd-creds`: a 0600 file.
    Plain,
}

fn units_dir() -> PathBuf {
    let base = std::env::var("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| paths::home().join(".config"));
    base.join("systemd/user")
}

fn credential_dir() -> PathBuf {
    paths::config_dir().join("credentials")
}

pub fn credential_path(rule_id: &str) -> PathBuf {
    credential_dir().join(format!("{rule_id}.cred"))
}

fn plain_credential_path(rule_id: &str) -> PathBuf {
    credential_dir().join(format!("{rule_id}.pass"))
}

/// Which credential file exists for a rule, if any.
pub fn credential_kind(rule_id: &str) -> Option<CredentialKind> {
    if credential_path(rule_id).is_file() {
        Some(CredentialKind::Encrypted)
    } else if plain_credential_path(rule_id).is_file() {
        Some(CredentialKind::Plain)
    } else {
        None
    }
}

pub fn remove_credential(rule_id: &str) {
    let _ = std::fs::remove_file(credential_path(rule_id));
    let _ = std::fs::remove_file(plain_credential_path(rule_id));
}

/// Reads back a rule password without asking the user. The GUI uses this to
/// start a backup while the backup itself is still locked for viewing, and the
/// generated systemd units use systemd's `$CREDENTIALS_DIRECTORY` instead.
pub fn load_credential(rule_id: &str) -> Result<String, String> {
    let encrypted = credential_path(rule_id);
    if encrypted.is_file() {
        let output = Command::new("systemd-creds")
            .args([
                "decrypt",
                "--user",
                "--no-ask-password",
                "--name",
                CREDENTIAL_NAME,
            ])
            .arg(&encrypted)
            .arg("-")
            .output();
        match output {
            Ok(result) if result.status.success() => {
                let password = String::from_utf8_lossy(&result.stdout).trim().to_string();
                if password.is_empty() {
                    return Err("the saved password is empty".to_string());
                }
                return Ok(password);
            }
            Ok(result) => {
                let detail = String::from_utf8_lossy(&result.stderr).trim().to_string();
                crate::logln(&format!(
                    "schedule: cannot decrypt the credential for {rule_id}: {detail}"
                ));
                // A plain file may still be present from a fallback; try it
                // below instead of failing immediately.
            }
            Err(error) => {
                crate::logln(&format!("schedule: cannot run systemd-creds: {error}"));
            }
        }
    }

    let plain = plain_credential_path(rule_id);
    if plain.is_file() {
        let password = std::fs::read_to_string(&plain)
            .map_err(|error| error.to_string())?
            .trim()
            .to_string();
        if password.is_empty() {
            return Err("the saved password is empty".to_string());
        }
        return Ok(password);
    }

    Err("no saved password".to_string())
}

fn write_private(path: &Path, contents: &[u8]) -> Result<(), String> {
    std::fs::write(path, contents).map_err(|error| error.to_string())?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
        .map_err(|error| error.to_string())
}

/// Saves a rule password as a systemd credential. Prefers the encrypted form
/// (bound to the user and machine); falls back to a private file when
/// `systemd-creds` is unavailable, so automatic backups still work.
pub fn store_credential(rule_id: &str, password: &str) -> Result<CredentialKind, String> {
    let directory = credential_dir();
    std::fs::create_dir_all(&directory).map_err(|error| error.to_string())?;
    let _ = std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700));

    let encrypted = credential_path(rule_id);
    let plain = plain_credential_path(rule_id);
    let temporary = directory.join(format!(".{rule_id}-{}.tmp", std::process::id()));
    write_private(&temporary, password.as_bytes())?;

    let output = Command::new("systemd-creds")
        .args([
            "encrypt",
            "--user",
            "--no-ask-password",
            "--name",
            CREDENTIAL_NAME,
            "--with-key=auto",
        ])
        .arg(&temporary)
        .arg(&encrypted)
        .output();

    let encrypted_ok = matches!(output, Ok(ref result) if result.status.success());
    let _ = std::fs::remove_file(&temporary);

    if encrypted_ok {
        let _ = std::fs::set_permissions(&encrypted, std::fs::Permissions::from_mode(0o600));
        let _ = std::fs::remove_file(&plain);
        return Ok(CredentialKind::Encrypted);
    }

    if let Ok(result) = output {
        let detail = String::from_utf8_lossy(&result.stderr).trim().to_string();
        crate::logln(&format!(
            "schedule: systemd-creds failed for {rule_id}: {detail}"
        ));
    }
    write_private(&plain, password.as_bytes())?;
    let _ = std::fs::remove_file(&encrypted);
    Ok(CredentialKind::Plain)
}

fn executable() -> String {
    std::env::current_exe()
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_else(|_| "kustos".to_string())
}

fn systemctl(arguments: &[&str]) -> Result<String, String> {
    let output = Command::new("systemctl")
        .arg("--user")
        .args(arguments)
        .output()
        .map_err(|error| format!("cannot run systemctl: {error}"))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
    }
}

fn service_name(rule_id: &str) -> String {
    format!("{UNIT_PREFIX}{rule_id}.service")
}

fn timer_name(rule_id: &str, index: usize) -> String {
    format!("{UNIT_PREFIX}{rule_id}-{index}.timer")
}

fn unit_description(rule: &BackupRule) -> String {
    let name: String = rule
        .name
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    // systemd expands % specifiers even in Description.
    let name = name.replace('%', "%%");
    if name.trim().is_empty() {
        format!("Kustos backup rule {}", rule.id)
    } else {
        format!("Kustos backup: {} ({})", name.trim(), rule.id)
    }
}

/// Makes a path safe for a systemd unit file. `%` introduces specifiers, so it
/// must be doubled.
fn unit_path(path: &Path) -> String {
    path.to_string_lossy().replace('%', "%%")
}

fn service_body(rule: &BackupRule, kind: CredentialKind) -> String {
    let credential = credential_path(&rule.id);
    let load = match kind {
        CredentialKind::Encrypted => format!(
            "LoadCredentialEncrypted={CREDENTIAL_NAME}:{}",
            unit_path(&credential)
        ),
        CredentialKind::Plain => format!(
            "LoadCredential={CREDENTIAL_NAME}:{}",
            unit_path(&plain_credential_path(&rule.id))
        ),
    };
    let power = if rule.only_on_ac {
        "ConditionACPower=true\n"
    } else {
        ""
    };
    format!(
        "[Unit]\n\
         Description={}\n\
         \n\
         [Service]\n\
         Type=exec\n\
         ExecStart=\"{}\" --backup --rule {} --quiet\n\
         {}\n\
         {}\
         Nice=10\n\
         IOSchedulingClass=idle\n\
         Restart=on-failure\n\
         RestartSec=15min\n",
        unit_description(rule),
        executable(),
        rule.id,
        load,
        power
    )
}

/// Calendar date field for a schedule: `*-*-*`, `Mon..Fri`, `Sat,Sun`,
/// `Mon,Wed,Fri`, `*-*-1,15` or `*-*-1/3`.
fn date_spec(schedule: &RuleSchedule) -> String {
    match schedule.days.as_str() {
        DAYS_WEEKDAYS => "Mon..Fri".to_string(),
        DAYS_WEEKENDS => "Sat,Sun".to_string(),
        DAYS_CUSTOM => weekday_spec(&schedule.weekdays),
        DAYS_MONTHLY => {
            if schedule.monthday_step > 1 {
                format!("*-*-1/{}", schedule.monthday_step)
            } else if schedule.monthdays.is_empty() {
                "*-*-*".to_string()
            } else {
                let days: Vec<String> = schedule.monthdays.iter().map(u32::to_string).collect();
                format!("*-*-{}", days.join(","))
            }
        }
        DAYS_EVERY => "*-*-*".to_string(),
        _ => "*-*-*".to_string(),
    }
}

/// Weekday field with consecutive days collapsed into ranges, e.g.
/// `Mon..Fri` or `Mon,Wed,Fri`.
fn weekday_spec(days: &[u32]) -> String {
    const NAMES: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
    let mut days: Vec<u32> = days
        .iter()
        .copied()
        .filter(|day| (1..=7).contains(day))
        .collect();
    days.sort_unstable();
    days.dedup();
    if days.is_empty() || days.len() == 7 {
        return "*-*-*".to_string();
    }
    let mut parts: Vec<String> = Vec::new();
    let mut index = 0;
    while index < days.len() {
        let start = days[index];
        let mut end = start;
        while index + 1 < days.len() && days[index + 1] == end + 1 {
            index += 1;
            end = days[index];
        }
        if end - start >= 2 {
            parts.push(format!(
                "{}..{}",
                NAMES[(start - 1) as usize],
                NAMES[(end - 1) as usize]
            ));
        } else if start == end {
            parts.push(NAMES[(start - 1) as usize].to_string());
        } else {
            parts.push(NAMES[(start - 1) as usize].to_string());
            parts.push(NAMES[(end - 1) as usize].to_string());
        }
        index += 1;
    }
    parts.join(",")
}

/// The `[Timer]` section. Kept separate so it can be unit tested without
/// systemd present.
fn timer_section(schedule: &RuleSchedule) -> String {
    let mut lines = String::new();
    if schedule.mode == SCHEDULE_INTERVAL {
        lines.push_str("OnActiveSec=5min\n");
        lines.push_str(&format!("OnUnitActiveSec={}min\n", schedule.minutes));
    } else if schedule.mode == SCHEDULE_CALENDAR {
        let dates = date_spec(schedule);
        // One line per clock time keeps the generated units readable and lets
        // systemd report each elapse separately.
        for time in &schedule.times {
            lines.push_str(&format!("OnCalendar={dates} {time}:00\n"));
        }
        if schedule.catch_up {
            lines.push_str("Persistent=true\n");
        }
    }
    if schedule.delay_minutes > 0 {
        lines.push_str(&format!(
            "RandomizedDelaySec={}min\n",
            schedule.delay_minutes
        ));
    }
    lines.push_str("AccuracySec=1min\n");
    lines
}

fn timer_body(rule: &BackupRule, schedule: &RuleSchedule, index: usize) -> String {
    let description = if rule.schedules.len() > 1 {
        format!("{} [{}]", unit_description(rule), index + 1)
    } else {
        unit_description(rule)
    };
    format!(
        "[Unit]\n\
         Description={}\n\
         \n\
         [Timer]\n\
         Unit={}\n\
         {}\n\
         [Install]\n\
         WantedBy=timers.target\n",
        description,
        service_name(&rule.id),
        timer_section(schedule)
    )
}

fn scheduled_rules(rules: &[BackupRule]) -> Vec<&BackupRule> {
    rules
        .iter()
        .filter(|rule| rule.enabled && rule.has_enabled_schedule() && !rule.id.is_empty())
        .collect()
}

fn remove_unit_file(directory: &Path, name: &str) {
    let path = directory.join(name);
    if path.exists() {
        let _ = systemctl(&["disable", "--now", name]);
        let _ = std::fs::remove_file(path);
    }
}

/// Unit files left behind by this or an older version.
fn our_unit_files(directory: &Path) -> Vec<String> {
    let mut files = Vec::new();
    let Ok(entries) = std::fs::read_dir(directory) else {
        return files;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let ours = (name.starts_with(UNIT_PREFIX)
            || name.starts_with("kustos-backup@")
            || name == LEGACY_TIMER
            || name == LEGACY_SERVICE)
            && (name.ends_with(".timer") || name.ends_with(".service"));
        if ours {
            files.push(name);
        }
    }
    files
}

/// Rewrites the user units so that exactly the enabled rules with a saved
/// password have a service and a timer. Returns the first error or warning;
/// the unit files are still written, because a failed `systemctl` (no user
/// session) should not lose the configuration.
pub fn sync(rules: &[BackupRule]) -> Result<(), String> {
    let directory = units_dir();
    std::fs::create_dir_all(&directory).map_err(|error| error.to_string())?;

    let mut messages: Vec<String> = Vec::new();
    // One shared service per rule, one timer per enabled schedule.
    let mut installed: Vec<(&BackupRule, CredentialKind, Vec<(usize, &RuleSchedule)>)> = Vec::new();
    for rule in scheduled_rules(rules) {
        let schedules: Vec<(usize, &RuleSchedule)> = rule
            .schedules
            .iter()
            .enumerate()
            .filter(|(_, schedule)| schedule.enabled)
            .collect();
        if schedules.is_empty() {
            continue;
        }
        match credential_kind(&rule.id) {
            Some(kind) => installed.push((rule, kind, schedules)),
            None => messages.push(format!(
                "rule '{}': set a backup password to enable automatic backups",
                if rule.name.trim().is_empty() {
                    rule.id.clone()
                } else {
                    rule.name.clone()
                }
            )),
        }
    }

    let mut desired: Vec<String> = Vec::new();
    for (rule, _, schedules) in &installed {
        desired.push(service_name(&rule.id));
        for (index, _) in schedules {
            desired.push(timer_name(&rule.id, *index));
        }
    }
    for name in our_unit_files(&directory) {
        if !desired.contains(&name) || name == LEGACY_TEMPLATE {
            remove_unit_file(&directory, &name);
        }
    }

    for (rule, kind, schedules) in &installed {
        std::fs::write(directory.join(service_name(&rule.id)), service_body(rule, *kind))
            .map_err(|error| error.to_string())?;
        for (index, schedule) in schedules {
            std::fs::write(
                directory.join(timer_name(&rule.id, *index)),
                timer_body(rule, schedule, *index),
            )
            .map_err(|error| error.to_string())?;
        }
    }

    if let Err(error) = systemctl(&["daemon-reload"]) {
        messages.push(error);
    }
    for (rule, _, schedules) in &installed {
        for (index, _) in schedules {
            let timer = timer_name(&rule.id, *index);
            if let Err(error) = systemctl(&["enable", "--now", &timer]) {
                messages.push(format!("{timer}: {error}"));
            }
        }
    }
    if messages.is_empty() {
        Ok(())
    } else {
        Err(messages.join("; "))
    }
}

/// Number of rule timers currently installed on disk.
pub fn scheduled_count() -> usize {
    let directory = units_dir();
    let Ok(entries) = std::fs::read_dir(&directory) else {
        return 0;
    };
    entries
        .flatten()
        .filter(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            name.starts_with(UNIT_PREFIX) && name.ends_with(".timer")
        })
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{DAYS_CUSTOM, DAYS_MONTHLY, DAYS_WEEKDAYS};
    use chrono::NaiveDate;

    fn rule() -> BackupRule {
        BackupRule {
            id: "r1".into(),
            name: "Work".into(),
            enabled: true,
            schedules: vec![RuleSchedule {
                enabled: true,
                mode: SCHEDULE_CALENDAR.into(),
                times: vec!["07:05".into()],
                days: DAYS_EVERY.into(),
                ..Default::default()
            }],
            key_id: "a1b2c3d4".into(),
            ..Default::default()
        }
    }

    #[test]
    fn interval_timer_uses_minutes() {
        let mut rule = rule();
        rule.schedules[0].mode = SCHEDULE_INTERVAL.into();
        rule.schedules[0].minutes = 30;
        let section = timer_section(&rule.schedules[0]);
        assert!(section.contains("OnUnitActiveSec=30min"));
        assert!(!section.contains("OnCalendar"));
        assert!(!section.contains("Persistent"));
    }

    #[test]
    fn daily_timer_uses_every_clock_time() {
        let mut rule = rule();
        rule.schedules[0].times = vec!["18:00".into(), "02:00".into()];
        let section = timer_section(&rule.schedules[0]);
        assert!(section.contains("OnCalendar=*-*-* 18:00:00"));
        assert!(section.contains("OnCalendar=*-*-* 02:00:00"));
        assert!(section.contains("Persistent=true"));
    }

    #[test]
    fn weekly_timer_lists_selected_weekdays() {
        let mut rule = rule();
        rule.schedules[0].days = DAYS_CUSTOM.into();
        rule.schedules[0].weekdays = vec![3, 1, 5];
        let section = timer_section(&rule.schedules[0]);
        assert!(section.contains("OnCalendar=Mon,Wed,Fri 07:05:00"));
    }

    #[test]
    fn weekdays_and_weekends_presets_are_compact() {
        let mut weekdays = rule();
        weekdays.schedules[0].days = DAYS_WEEKDAYS.into();
        assert!(timer_section(&weekdays.schedules[0]).contains("OnCalendar=Mon..Fri 07:05:00"));

        let mut weekends = rule();
        weekends.schedules[0].days = DAYS_WEEKENDS.into();
        assert!(timer_section(&weekends.schedules[0]).contains("OnCalendar=Sat,Sun 07:05:00"));
    }

    #[test]
    fn weekly_timer_with_all_days_is_daily() {
        let mut rule = rule();
        rule.schedules[0].days = DAYS_CUSTOM.into();
        rule.schedules[0].weekdays = vec![1, 2, 3, 4, 5, 6, 7];
        assert!(timer_section(&rule.schedules[0]).contains("OnCalendar=*-*-* 07:05:00"));
    }

    #[test]
    fn monthly_timer_supports_a_day_list() {
        let mut rule = rule();
        rule.schedules[0].days = DAYS_MONTHLY.into();
        rule.schedules[0].times = vec!["02:00".into(), "18:00".into()];
        rule.schedules[0].monthdays = vec![1, 15, 31];
        let section = timer_section(&rule.schedules[0]);
        assert!(section.contains("OnCalendar=*-*-1,15,31 02:00:00"));
        assert!(section.contains("OnCalendar=*-*-1,15,31 18:00:00"));
    }

    #[test]
    fn monthly_timer_supports_every_nth_day() {
        let mut rule = rule();
        rule.schedules[0].days = DAYS_MONTHLY.into();
        rule.schedules[0].monthday_step = 3;
        assert!(timer_section(&rule.schedules[0]).contains("OnCalendar=*-*-1/3 07:05:00"));
    }

    #[test]
    fn random_delay_is_written_when_requested() {
        let mut rule = rule();
        rule.schedules[0].delay_minutes = 20;
        assert!(timer_section(&rule.schedules[0]).contains("RandomizedDelaySec=20min"));
        rule.schedules[0].delay_minutes = 0;
        assert!(!timer_section(&rule.schedules[0]).contains("RandomizedDelaySec"));
    }

    #[test]
    fn catch_up_can_be_disabled() {
        let mut rule = rule();
        rule.schedules[0].catch_up = false;
        assert!(!timer_section(&rule.schedules[0]).contains("Persistent=true"));
    }

    #[test]
    fn disabled_rules_have_no_timer() {
        let mut rule = rule();
        rule.schedules[0].enabled = false;
        assert!(scheduled_rules(&[rule]).is_empty());
    }

    #[test]
    fn each_rule_gets_a_service_and_each_schedule_a_timer() {
        let rule = rule();
        assert_eq!(service_name("r1"), "kustos-backup-r1.service");
        assert_eq!(timer_name("r1", 0), "kustos-backup-r1-0.timer");
        let timer = timer_body(&rule, &rule.schedules[0], 0);
        assert!(timer.contains("Unit=kustos-backup-r1.service"));
        assert!(timer.contains("WantedBy=timers.target"));
    }

    #[test]
    fn the_encrypted_service_uses_a_systemd_credential() {
        let rule = rule();
        let service = service_body(&rule, CredentialKind::Encrypted);
        assert!(service.contains("--backup --rule r1 --quiet"));
        assert!(service.contains("LoadCredentialEncrypted=kustos-password:"));
        assert!(service.contains("Restart=on-failure"));
        assert!(!service.contains("KUSTOS_PASSWORD="));

        let plain = service_body(&rule, CredentialKind::Plain);
        assert!(plain.contains("LoadCredential=kustos-password:"));
    }

    #[test]
    fn ac_power_condition_is_added_to_the_service() {
        let mut rule = rule();
        rule.only_on_ac = true;
        assert!(service_body(&rule, CredentialKind::Encrypted).contains("ConditionACPower=true"));
    }

    #[test]
    fn each_schedule_gets_its_own_timer_and_description() {
        let mut rule = rule();
        let mut second = rule.schedules[0].clone();
        second.days = DAYS_WEEKDAYS.into();
        rule.schedules.push(second);
        assert_eq!(timer_name("r1", 1), "kustos-backup-r1-1.timer");
        let first = timer_body(&rule, &rule.schedules[0], 0);
        let second = timer_body(&rule, &rule.schedules[1], 1);
        assert!(first.contains("Kustos backup: Work (r1) [1]"));
        assert!(second.contains("Kustos backup: Work (r1) [2]"));
        assert!(first.contains("Unit=kustos-backup-r1.service"));
        assert!(second.contains("Unit=kustos-backup-r1.service"));
    }

    #[test]
    fn a_rule_is_scheduled_when_any_entry_is_enabled() {
        let mut rule = rule();
        rule.schedules[0].enabled = false;
        let mut second = rule.schedules[0].clone();
        second.enabled = true;
        rule.schedules.push(second);
        assert!(rule.has_enabled_schedule());
        assert_eq!(scheduled_rules(&[rule]).len(), 1);
    }

    #[test]
    fn next_runs_cover_multiple_times_and_selected_weekdays() {
        let mut rule = rule();
        rule.schedules[0].days = DAYS_CUSTOM.into();
        rule.schedules[0].weekdays = vec![3, 6];
        rule.schedules[0].times = vec!["02:00".into(), "18:00".into()];
        let from = NaiveDate::from_ymd_opt(2026, 11, 22)
            .unwrap()
            .and_hms_opt(12, 0, 0)
            .unwrap();
        let runs = rule.schedules[0].next_runs_naive(from, 4);
        assert_eq!(runs.len(), 4);
        assert_eq!(runs[0].to_string(), "2026-11-25 02:00:00");
        assert_eq!(runs[1].to_string(), "2026-11-25 18:00:00");
        assert_eq!(runs[2].to_string(), "2026-11-28 02:00:00");
        assert_eq!(runs[3].to_string(), "2026-11-28 18:00:00");
    }

    #[test]
    fn next_runs_for_weekdays_skip_the_weekend() {
        let mut rule = rule();
        rule.schedules[0].days = DAYS_WEEKDAYS.into();
        let from = NaiveDate::from_ymd_opt(2026, 11, 27)
            .unwrap()
            .and_hms_opt(20, 0, 0)
            .unwrap();
        let runs = rule.schedules[0].next_runs_naive(from, 1);
        assert_eq!(runs[0].to_string(), "2026-11-30 07:05:00");
    }

    #[test]
    fn next_runs_for_every_third_day_restart_each_month() {
        let mut rule = rule();
        rule.schedules[0].days = DAYS_MONTHLY.into();
        rule.schedules[0].monthday_step = 3;
        let from = NaiveDate::from_ymd_opt(2026, 11, 22)
            .unwrap()
            .and_hms_opt(12, 0, 0)
            .unwrap();
        let runs = rule.schedules[0].next_runs_naive(from, 3);
        assert_eq!(runs[0].to_string(), "2026-11-25 07:05:00");
        assert_eq!(runs[1].to_string(), "2026-11-28 07:05:00");
        assert_eq!(runs[2].to_string(), "2026-12-01 07:05:00");
    }
}
