// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 B612S <sem.alimov@inbox.ru>

import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

// One independent schedule of a backup rule. A rule may have several of
// these; they share the rule's sources, exclusions and credential but get
// their own systemd timer.
Rectangle {
    id: editor

    property string ruleId: ""
    property int scheduleIndex: 0
    property bool removable: true
    property var schedule: ({
        enabled: false, mode: "calendar", repeat: "daily", minutes: 60,
        times: ["03:00"], days: "every", weekdays: [1, 2, 3, 4, 5],
        monthdays: [1], monthdayStep: 1, delayMinutes: 0, catchUp: true
    })

    signal changed()
    signal removeRequested()

    // Controls do not exist yet when the parent first assigns `schedule`.
    property bool uiReady: false

    implicitHeight: content.implicitHeight + 24
    radius: 6
    color: Qt.rgba(Kirigami.Theme.textColor.r, Kirigami.Theme.textColor.g,
                   Kirigami.Theme.textColor.b, 0.035)
    border.width: 1
    border.color: Qt.rgba(Kirigami.Theme.textColor.r, Kirigami.Theme.textColor.g,
                          Kirigami.Theme.textColor.b, 0.10)

    function pad2(value) {
        return value < 10 ? "0" + value : String(value);
    }

    function timeList(times) {
        return times.join(", ");
    }

    function weekdayList(days) {
        if (days.length === 7)
            return qsTr("rule_every_day");
        const names = [qsTr("weekday_short_mon"), qsTr("weekday_short_tue"),
                       qsTr("weekday_short_wed"), qsTr("weekday_short_thu"),
                       qsTr("weekday_short_fri"), qsTr("weekday_short_sat"),
                       qsTr("weekday_short_sun")];
        const result = [];
        for (let day = 1; day <= 7; ++day) {
            if (days.indexOf(day) !== -1)
                result.push(names[day - 1]);
        }
        return result.join(", ");
    }

    function monthdayList(days) {
        return days.join(", ");
    }

    function repeatValue(schedule) {
        return schedule && schedule.repeat ? schedule.repeat : "daily";
    }

    function intervalUnit(minutes) {
        if (minutes % 1440 === 0)
            return 2;
        if (minutes % 60 === 0)
            return 1;
        return 0;
    }

    function intervalUnitFactor(index) {
        return [1, 60, 1440][index];
    }

    // Deliberately ignores `enabled`: a disabled card still shows what it
    // would do, the switch in its header shows the state.
    function describe(schedule) {
        if (schedule.mode === "interval") {
            if (schedule.minutes % 1440 === 0)
                return qsTr("schedule_every_days").arg(schedule.minutes / 1440);
            if (schedule.minutes % 60 === 0)
                return qsTr("schedule_every_hours").arg(schedule.minutes / 60);
            return qsTr("schedule_every_minutes").arg(schedule.minutes);
        }
        const times = timeList(schedule.times);
        if (schedule.days === "weekdays")
            return qsTr("rule_weekdays_at").arg(times);
        if (schedule.days === "weekends")
            return qsTr("rule_weekends_at").arg(times);
        if (schedule.days === "custom") {
            if (schedule.weekdays.length === 7)
                return qsTr("rule_daily_at").arg(times);
            return qsTr("rule_weekly_at").arg(weekdayList(schedule.weekdays)).arg(times);
        }
        if (schedule.days === "monthly") {
            if (schedule.monthdayStep > 1)
                return qsTr("rule_monthly_every_at").arg(schedule.monthdayStep).arg(times);
            return qsTr("rule_monthly_at").arg(monthdayList(schedule.monthdays)).arg(times);
        }
        return qsTr("rule_daily_at").arg(times);
    }

    // Bindings on SpinBoxes/ComboBoxes are broken by a user edit. Re-apply the
    // model every time the parent hands us a new schedule object.
    function syncControls() {
        if (!schedule || !uiReady)
            return;
        enabledSwitch.checked = schedule.enabled;
        const repeat = repeatValue(schedule);
        for (let i = 0; i < repeatBox.model.length; ++i) {
            if (repeatBox.model[i].value === repeat) {
                repeatBox.currentIndex = i;
                break;
            }
        }
        const unit = intervalUnit(schedule.minutes);
        intervalUnitBox.currentIndex = unit;
        intervalCountSpin.value = Math.max(intervalCountSpin.from,
            Math.round(schedule.minutes / intervalUnitFactor(unit)));
        monthdayStepSpin.value = schedule.monthdayStep;
        delaySpin.value = schedule.delayMinutes;
        catchUpBox.checked = schedule.catchUp;
        for (let i = 0; i < 7; ++i) {
            const item = weekdayRepeater.itemAt(i);
            if (item)
                item.checked = schedule.weekdays.indexOf(i + 1) !== -1;
        }
    }

    // Re-read this schedule after a setter so the card updates immediately,
    // without rebuilding the whole dialog and losing SpinBox focus.
    function reload() {
        const latest = Config.schedule(editor.ruleId, editor.scheduleIndex);
        if (latest && latest.times)
            editor.schedule = latest;
    }

    function commit() {
        reload();
        editor.changed();
    }

    onScheduleChanged: syncControls()
    Component.onCompleted: {
        uiReady = true;
        syncControls();
    }

    ColumnLayout {
        id: content
        anchors.left: parent.left
        anchors.right: parent.right
        anchors.top: parent.top
        anchors.margins: 12
        spacing: 10

        RowLayout {
            Layout.fillWidth: true
            spacing: 8

            Label {
                Layout.fillWidth: true
                text: qsTr("rule_schedule_number").arg(editor.scheduleIndex + 1)
                font.pixelSize: 14
                font.weight: Font.DemiBold
                elide: Text.ElideRight
                color: Kirigami.Theme.textColor
            }
            Label {
                text: qsTr("rule_enabled")
                font.pixelSize: 12
                color: Kirigami.Theme.textColor
            }
            Switch {
                id: enabledSwitch
                checked: editor.schedule.enabled
                onToggled: {
                    // A refresh also assigns `checked`; do not bounce that
                    // programmatic change back into the configuration.
                    if (editor.schedule.enabled === checked)
                        return;
                    Config.setRuleScheduleEnabled(editor.ruleId, editor.scheduleIndex, checked);
                    editor.commit();
                }
            }
            ToolButton {
                implicitWidth: 28
                implicitHeight: 28
                padding: 0
                icon.name: "list-remove"
                icon.width: 14
                icon.height: 14
                enabled: editor.removable
                onClicked: editor.removeRequested()
                ToolTip.text: qsTr("rule_schedule_remove")
                ToolTip.visible: hovered
            }
        }

        // Repeat pattern.
        Flow {
            Layout.fillWidth: true
            spacing: 10

            ComboBox {
                id: repeatBox
                width: 220
                font.pixelSize: 13
                model: [
                    { value: "interval", text: qsTr("rule_repeat_interval") },
                    { value: "daily", text: qsTr("rule_repeat_daily") },
                    { value: "weekdays", text: qsTr("rule_repeat_weekdays") },
                    { value: "weekends", text: qsTr("rule_repeat_weekends") },
                    { value: "custom", text: qsTr("rule_repeat_custom") },
                    { value: "monthly", text: qsTr("rule_repeat_monthly") }
                ]
                textRole: "text"
                valueRole: "value"
                currentIndex: {
                    const value = editor.repeatValue(editor.schedule);
                    for (let i = 0; i < model.length; ++i) {
                        if (model[i].value === value)
                            return i;
                    }
                    return 1;
                }
                onActivated: (index) => {
                    Config.setRuleRepeat(editor.ruleId, editor.scheduleIndex,
                                         model[index].value);
                    editor.commit();
                }
            }

            RowLayout {
                visible: editor.schedule.mode === "interval"
                spacing: 6

                SpinBox {
                    id: intervalCountSpin
                    from: editor.schedule.minutes % 1440 === 0 ? 1
                          : (editor.schedule.minutes % 60 === 0 ? 1 : 5)
                    to: editor.schedule.minutes % 1440 === 0 ? 365
                        : (editor.schedule.minutes % 60 === 0 ? 8760 : 525600)
                    stepSize: 1
                    value: Math.max(from, Math.round(
                        editor.schedule.minutes
                        / editor.intervalUnitFactor(
                              editor.intervalUnit(editor.schedule.minutes))))
                    textFromValue: (value) => String(value)
                    valueFromText: (text) => parseInt(text, 10) || from
                    onValueModified: {
                        const factor = editor.intervalUnitFactor(
                            editor.intervalUnit(editor.schedule.minutes));
                        Config.setRuleScheduleMinutes(editor.ruleId, editor.scheduleIndex,
                                                      value * factor);
                        editor.commit();
                    }
                }

                ComboBox {
                    id: intervalUnitBox
                    width: 110
                    font.pixelSize: 13
                    model: [qsTr("rule_unit_minutes"), qsTr("rule_unit_hours"),
                            qsTr("rule_unit_days")]
                    currentIndex: editor.intervalUnit(editor.schedule.minutes)
                    onActivated: (index) => {
                        const factor = editor.intervalUnitFactor(index);
                        const count = Math.max(1, Math.round(
                            editor.schedule.minutes / factor));
                        Config.setRuleScheduleMinutes(editor.ruleId, editor.scheduleIndex,
                                                      count * factor);
                        editor.commit();
                    }
                }
            }
        }
        Label {
            Layout.fillWidth: true
            visible: editor.schedule.mode === "interval"
            text: qsTr("rule_interval_hint")
            font.pixelSize: 11
            wrapMode: Text.WordWrap
            opacity: 0.6
            color: Kirigami.Theme.textColor
        }

        // Clock times: a schedule may run several times per day.
        Label {
            Layout.fillWidth: true
            visible: editor.schedule.mode === "calendar"
            text: qsTr("rule_times_title")
            font.pixelSize: 12
            font.weight: Font.DemiBold
            color: Kirigami.Theme.textColor
        }
        Flow {
            Layout.fillWidth: true
            spacing: 6
            visible: editor.schedule.mode === "calendar"

            Repeater {
                model: editor.schedule.times

                delegate: Rectangle {
                    implicitWidth: timeChip.implicitWidth + 12
                    implicitHeight: 28
                    radius: 14
                    color: Qt.rgba(Kirigami.Theme.textColor.r,
                                   Kirigami.Theme.textColor.g,
                                   Kirigami.Theme.textColor.b, 0.09)

                    RowLayout {
                        id: timeChip
                        anchors.centerIn: parent
                        spacing: 2

                        Label {
                            text: modelData
                            font.pixelSize: 12
                            color: Kirigami.Theme.textColor
                        }
                        ToolButton {
                            implicitWidth: 22
                            implicitHeight: 22
                            padding: 0
                            icon.name: "list-remove"
                            icon.width: 12
                            icon.height: 12
                            enabled: editor.schedule.times.length > 1
                            onClicked: {
                                Config.removeRuleScheduleTime(editor.ruleId,
                                                              editor.scheduleIndex, index);
                                editor.commit();
                            }
                            ToolTip.text: qsTr("rule_time_remove")
                            ToolTip.visible: hovered
                        }
                    }
                }
            }
        }
        RowLayout {
            Layout.fillWidth: true
            spacing: 6
            visible: editor.schedule.mode === "calendar"

            SpinBox {
                id: newTimeHour
                from: 0
                to: 23
                editable: true
                value: 3
                textFromValue: (value) => editor.pad2(value)
                valueFromText: (text) => {
                    const parsed = parseInt(text, 10);
                    return isNaN(parsed) ? 0 : Math.max(0, Math.min(23, parsed));
                }
            }
            Label {
                text: ":"
                font.pixelSize: 14
                color: Kirigami.Theme.textColor
            }
            SpinBox {
                id: newTimeMinute
                from: 0
                to: 59
                stepSize: 5
                editable: true
                value: 0
                textFromValue: (value) => editor.pad2(value)
                valueFromText: (text) => {
                    const parsed = parseInt(text, 10);
                    return isNaN(parsed) ? 0 : Math.max(0, Math.min(59, parsed));
                }
            }
            Button {
                text: qsTr("rule_add_time")
                icon.name: "list-add"
                onClicked: {
                    Config.addRuleScheduleTime(editor.ruleId, editor.scheduleIndex,
                        editor.pad2(newTimeHour.value) + ":" + editor.pad2(newTimeMinute.value));
                    editor.commit();
                }
            }
            Item { Layout.fillWidth: true }
        }

        // Weekday picker for the custom repeat.
        Flow {
            Layout.fillWidth: true
            spacing: 4
            visible: editor.schedule.mode === "calendar"
                     && editor.schedule.days === "custom"

            Repeater {
                id: weekdayRepeater
                model: 7

                delegate: CheckBox {
                    readonly property int isoDay: index + 1
                    text: {
                        const names = [qsTr("weekday_short_mon"), qsTr("weekday_short_tue"),
                                       qsTr("weekday_short_wed"), qsTr("weekday_short_thu"),
                                       qsTr("weekday_short_fri"), qsTr("weekday_short_sat"),
                                       qsTr("weekday_short_sun")];
                        return names[isoDay - 1];
                    }
                    font.pixelSize: 11
                    leftPadding: 2
                    rightPadding: 2
                    spacing: 2
                    checked: editor.schedule.weekdays.indexOf(isoDay) !== -1
                    enabled: !checked || editor.schedule.weekdays.length > 1
                    onToggled: {
                        const wasSelected = editor.schedule.weekdays.indexOf(isoDay) !== -1;
                        if (wasSelected === checked)
                            return;
                        Config.setRuleWeekday(editor.ruleId, editor.scheduleIndex,
                                              isoDay, checked);
                        editor.commit();
                    }
                }
            }
        }

        // Monthly pattern: every N days, or a picked list.
        RowLayout {
            Layout.fillWidth: true
            spacing: 6
            visible: editor.schedule.mode === "calendar"
                     && editor.schedule.days === "monthly"

            Label {
                text: qsTr("rule_monthly_every")
                font.pixelSize: 13
                color: Kirigami.Theme.textColor
            }
            SpinBox {
                id: monthdayStepSpin
                from: 1
                to: 31
                value: editor.schedule.monthdayStep
                onValueModified: {
                    Config.setRuleMonthdayStep(editor.ruleId, editor.scheduleIndex, value);
                    editor.commit();
                }
            }
            Label {
                Layout.fillWidth: true
                text: qsTr("rule_monthly_every_suffix")
                font.pixelSize: 13
                wrapMode: Text.WordWrap
                color: Kirigami.Theme.textColor
            }
        }
        Label {
            Layout.fillWidth: true
            visible: editor.schedule.mode === "calendar"
                     && editor.schedule.days === "monthly"
                     && editor.schedule.monthdayStep > 1
            text: qsTr("rule_monthly_every_hint")
            font.pixelSize: 11
            wrapMode: Text.WordWrap
            opacity: 0.6
            color: Kirigami.Theme.textColor
        }
        RowLayout {
            Layout.fillWidth: true
            spacing: 6
            visible: editor.schedule.mode === "calendar"
                     && editor.schedule.days === "monthly"
                     && editor.schedule.monthdayStep === 1

            ComboBox {
                id: monthdayBox
                width: 90
                currentIndex: 0
                model: 31
            }
            Button {
                text: qsTr("rule_add_monthday")
                icon.name: "list-add"
                onClicked: {
                    Config.addRuleMonthday(editor.ruleId, editor.scheduleIndex,
                                           monthdayBox.currentIndex + 1);
                    editor.commit();
                }
            }
            Item { Layout.fillWidth: true }
        }
        Label {
            Layout.fillWidth: true
            visible: editor.schedule.mode === "calendar"
                     && editor.schedule.days === "monthly"
                     && editor.schedule.monthdayStep === 1
            text: qsTr("rule_monthday_hint")
            font.pixelSize: 11
            wrapMode: Text.WordWrap
            opacity: 0.6
            color: Kirigami.Theme.textColor
        }
        Flow {
            Layout.fillWidth: true
            spacing: 6
            visible: editor.schedule.mode === "calendar"
                     && editor.schedule.days === "monthly"
                     && editor.schedule.monthdayStep === 1

            Repeater {
                model: editor.schedule.monthdays

                delegate: Rectangle {
                    implicitWidth: monthChip.implicitWidth + 12
                    implicitHeight: 28
                    radius: 14
                    color: Qt.rgba(Kirigami.Theme.textColor.r,
                                   Kirigami.Theme.textColor.g,
                                   Kirigami.Theme.textColor.b, 0.09)

                    RowLayout {
                        id: monthChip
                        anchors.centerIn: parent
                        spacing: 2

                        Label {
                            text: qsTr("rule_monthday_value").arg(modelData)
                            font.pixelSize: 12
                            color: Kirigami.Theme.textColor
                        }
                        ToolButton {
                            implicitWidth: 22
                            implicitHeight: 22
                            padding: 0
                            icon.name: "list-remove"
                            icon.width: 12
                            icon.height: 12
                            enabled: editor.schedule.monthdays.length > 1
                            onClicked: {
                                Config.removeRuleMonthday(editor.ruleId,
                                                          editor.scheduleIndex, index);
                                editor.commit();
                            }
                            ToolTip.text: qsTr("rule_monthday_remove")
                            ToolTip.visible: hovered
                        }
                    }
                }
            }
        }

        RowLayout {
            Layout.fillWidth: true
            spacing: 8

            Label {
                text: qsTr("rule_schedule_delay")
                font.pixelSize: 13
                color: Kirigami.Theme.textColor
            }
            SpinBox {
                id: delaySpin
                from: 0
                to: 120
                stepSize: 5
                value: editor.schedule.delayMinutes
                textFromValue: (value) => value === 0 ? qsTr("rule_off")
                                                       : qsTr("rule_minutes_value").arg(value)
                valueFromText: (text) => parseInt(text, 10) || 0
                onValueModified: {
                    Config.setRuleScheduleDelay(editor.ruleId, editor.scheduleIndex, value);
                    editor.commit();
                }
            }
            Item { Layout.fillWidth: true }
        }
        CheckBox {
            id: catchUpBox
            Layout.fillWidth: true
            visible: editor.schedule.mode === "calendar"
            text: qsTr("rule_schedule_catch_up")
            checked: editor.schedule.catchUp
            onToggled: {
                if (editor.schedule.catchUp === checked)
                    return;
                Config.setRuleScheduleCatchUp(editor.ruleId, editor.scheduleIndex, checked);
                editor.commit();
            }
        }

        Label {
            Layout.fillWidth: true
            text: editor.describe(editor.schedule)
            font.pixelSize: 12
            font.weight: Font.DemiBold
            wrapMode: Text.WordWrap
            color: Kirigami.Theme.textColor
        }
    }
}
