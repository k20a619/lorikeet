import QtQuick
import QtQuick.Controls as QQC2
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

// Addresses kept in one setting, with a way to take each out and, if wanted, to add one.
ColumnLayout {
    id: root
    property string key
    property string empty // what to say when there are none
    property string adding // the hint in the box for a new one; no box without it
    readonly property var people: Mail.settings[key] ?? []
    function add() {
        const who = box.text.trim().toLowerCase()
        if (!/^\S*@\S+\.\S+$/.test(who)) return
        box.clear()
        Mail.saveSettings({[key]: people.filter(p => p !== who).concat([who])})
    }
    function remove(who) {
        // Through the engine, so its copy of the list is the one that changes.
        if (key === "blocked") Mail.call("block", {addr: who, on: false})
        else Mail.saveSettings({[key]: people.filter(p => p !== who)})
    }
    Layout.fillWidth: true
    spacing: Kirigami.Units.smallSpacing
    QQC2.Label { visible: root.people.length === 0 && text !== ""; Layout.fillWidth: true; wrapMode: Text.Wrap; opacity: 0.75; text: root.empty }
    Repeater {
        model: root.people
        RowLayout {
            id: row
            required property string modelData
            Layout.fillWidth: true
            QQC2.Label { Layout.fillWidth: true; text: row.modelData; textFormat: Text.PlainText; elide: Text.ElideMiddle }
            QQC2.ToolButton {
                icon.name: "edit-delete-remove"
                display: QQC2.AbstractButton.IconOnly
                text: qsTr("Remove %1").arg(row.modelData)
                onClicked: root.remove(row.modelData)
                QQC2.ToolTip.visible: hovered
                QQC2.ToolTip.text: text
            }
        }
    }
    RowLayout {
        visible: root.adding !== ""
        Layout.fillWidth: true
        TextBox { id: box; label: root.adding; placeholderText: root.adding; Layout.fillWidth: true; onAccepted: root.add() }
        QQC2.Button { icon.name: "list-add"; text: qsTr("Add"); enabled: /^\S*@\S+\.\S+$/.test(box.text.trim()); onClicked: root.add() }
    }
}
