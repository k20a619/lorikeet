import QtQuick
import QtQuick.Controls as QQC2
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

// Rules for new mail. Each is kept as soon as it is complete.
ColumnLayout {
    id: root
    objectName: "ruleList"
    property var host
    property var rules: []
    property var removed: null // the last one taken out, for Undo
    property int typed: 0
    property string result: ""
    readonly property var fields: ["from", "to", "subject"]
    readonly property var actions: ["move", "archive", "trash", "read", "star", "quiet"]
    readonly property var places: Mail.folders.filter(f => !["inbox", "sent", "drafts", "all", "starred", "important"].includes(f.role))
    spacing: Kirigami.Units.gridUnit

    function start() { rules = JSON.parse(JSON.stringify(Mail.settings.rules ?? [])); removed = null; result = "" }
    function complete(r) { return r.text.trim() !== "" && (r.action !== "move" || !!r.folder) }
    // Unfinished ones are kept as well; they just don't do anything yet.
    function save() {
        const all = rules.filter(r => r.text.trim() || r.folder)
        if (JSON.stringify(all) !== JSON.stringify(Mail.settings.rules ?? [])) Mail.saveSettings({rules: all})
    }
    function change(i, values) { Object.assign(rules[i], values); typed++; save() }
    // Not in the row itself, because changing the list destroys it.
    function remove(i) { removed = {at: i, was: rules[i]}; rules = rules.filter((r, n) => n !== i); save() }
    function run() {
        save()
        Mail.call("run_rules", {}, (r, e) => { result = e || (r.count === 0 ? qsTr("Nothing in the inbox matches.") : r.count === 1 ? qsTr("1 message sorted.") : qsTr("%1 messages sorted.").arg(r.count)) })
    }

    QQC2.Label {
        Layout.fillWidth: true
        wrapMode: Text.Wrap
        opacity: 0.75
        text: qsTr("New mail in your inbox is sorted by these rules, from the top. They run while this PC is on, so your phone may show a message before it moves.")
    }
    Repeater {
        model: root.rules
        ColumnLayout {
            id: entry
            objectName: "rule"
            required property var modelData
            required property int index
            readonly property var now: root.typed >= 0 ? Object.assign({}, root.rules[index]) : null
            Layout.fillWidth: true
            spacing: Kirigami.Units.smallSpacing
            RowLayout {
                Layout.fillWidth: true
                QQC2.ComboBox {
                    model: [qsTr("From contains"), qsTr("To contains"), qsTr("Subject contains")]
                    Accessible.name: qsTr("Look at") + ", " + displayText
                    currentIndex: Math.max(0, root.fields.indexOf(entry.modelData.field))
                    onActivated: i => root.change(entry.index, {field: root.fields[i]})
                }
                TextBox {
                    objectName: "ruleText"
                    label: qsTr("Text to look for")
                    Layout.fillWidth: true
                    text: entry.modelData.text
                    placeholderText: root.fields[1] === entry.now?.field || entry.now?.field === "from" ? qsTr("name or address") : qsTr("words")
                    onTextEdited: { root.rules[entry.index].text = text; root.typed++ }
                    onEditingFinished: root.save()
                }
                QQC2.Switch {
                    Accessible.name: qsTr("Use this rule")
                    checked: !entry.modelData.off
                    onToggled: root.change(entry.index, {off: !checked})
                    QQC2.ToolTip.visible: hovered
                    QQC2.ToolTip.text: Accessible.name
                }
                QQC2.ToolButton {
                    objectName: "removeRule"
                    icon.name: "edit-delete"
                    display: QQC2.AbstractButton.IconOnly
                    text: qsTr("Remove rule")
                    onClicked: root.remove(entry.index)
                    QQC2.ToolTip.visible: hovered
                    QQC2.ToolTip.text: text
                }
            }
            Flow {
                Layout.fillWidth: true
                spacing: Kirigami.Units.smallSpacing
                QQC2.ComboBox {
                    model: [qsTr("Move to a folder"), qsTr("Archive"), qsTr("Move to Trash"), qsTr("Mark as read"), qsTr("Star"), qsTr("Don't notify me")]
                    Accessible.name: qsTr("What to do") + ", " + displayText
                    currentIndex: Math.max(0, root.actions.indexOf(entry.modelData.action))
                    onActivated: i => root.change(entry.index, {action: root.actions[i]})
                }
                QQC2.ComboBox {
                    objectName: "ruleFolder"
                    visible: entry.now?.action === "move"
                    width: Math.min(implicitWidth, entry.width / 2)
                    model: root.places.map(f => Mail.accounts.length > 1 ? f.name + "  (" + (Mail.accounts.find(a => a.id === f.account)?.email ?? "") + ")" : f.name)
                    Accessible.name: qsTr("Folder") + ", " + displayText
                    displayText: currentIndex < 0 ? qsTr("Choose a folder") : currentText
                    currentIndex: root.places.findIndex(f => f.account === entry.now?.account && f.path === entry.now?.folder)
                    onActivated: i => root.change(entry.index, {folder: root.places[i].path, account: root.places[i].account})
                }
                QQC2.ComboBox {
                    visible: Mail.accounts.length > 1 && entry.now?.action !== "move"
                    width: Math.min(implicitWidth, entry.width / 2)
                    model: [qsTr("In every account")].concat(Mail.accounts.map(a => a.email))
                    Accessible.name: qsTr("Account") + ", " + displayText
                    currentIndex: Mail.accounts.findIndex(a => a.id === entry.now?.account) + 1
                    onActivated: i => root.change(entry.index, {account: i > 0 ? Mail.accounts[i - 1].id : 0})
                }
            }
            QQC2.Label {
                visible: text !== ""
                opacity: 0.75
                font: Kirigami.Theme.smallFont
                text: !entry.now?.text?.trim() ? qsTr("Add the text to look for.") : root.complete(entry.now) ? "" : qsTr("Choose a folder to use this rule.")
            }
        }
    }
    RowLayout {
        visible: !!root.removed
        QQC2.Label { Layout.fillWidth: true; text: qsTr("Rule removed.") }
        QQC2.Button { icon.name: "edit-undo"; text: qsTr("Undo"); onClicked: { const all = root.rules.slice(); all.splice(root.removed.at, 0, root.removed.was); root.removed = null; root.rules = all; root.save() } }
    }
    Flow {
        Layout.fillWidth: true
        spacing: Kirigami.Units.smallSpacing
        QQC2.Button { objectName: "addRule"; icon.name: "list-add"; text: qsTr("Add rule"); onClicked: root.rules = root.rules.concat([{field: "from", text: "", action: "move", folder: "", account: 0, off: false}]) }
        QQC2.Button { objectName: "runRules"; visible: root.typed >= 0 && root.rules.some(r => root.complete(r)); icon.name: "media-playback-start"; text: qsTr("Sort the inbox now"); onClicked: root.run() }
    }
    QQC2.Label { objectName: "ruleResult"; visible: text !== ""; text: root.result; opacity: 0.75 }
}
