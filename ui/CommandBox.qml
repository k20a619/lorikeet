import QtQuick
import QtQuick.Controls as QQC2
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

// Type a few letters of anything you want to do.
QQC2.Popup {
    id: root
    objectName: "palette"
    property var host
    property var entries: []
    property string prompt: ""
    readonly property var found: {
        const words = box.text.toLowerCase().split(/\s+/).filter(w => w)
        return entries.filter(e => words.every(w => e.name.toLowerCase().includes(w)))
    }

    function start(list, text) { entries = list; prompt = text; box.clear(); open(); box.forceActiveFocus(); menu.currentIndex = 0 }
    function showCommands() {
        const all = host.commands.map(c => ({name: c.name, keys: c.keys.join("  "), run: c.run}))
        for (const f of Mail.folders) all.push({name: qsTr("Go to %1").arg(where(f)), keys: "", run: () => host.goTo(f.id)})
        start(all, qsTr("What do you want to do?"))
    }
    function where(f) { return Mail.accounts.length > 1 ? f.name + "  " + (Mail.accounts.find(a => a.id === f.account)?.email ?? "") : f.name }
    // Mail can only move within its own account, so only those folders are offered.
    function showFolders(convs) {
        convs = convs ?? host.targets()
        if (convs.length === 0 || host.inOutbox) return
        const owners = convs.map(c => host.accountFor(c))
        if (owners.some(o => o !== owners[0])) { host.say(qsTr("These are from different accounts. Move one account's mail at a time.")); return }
        start(Mail.folders.filter(f => f.account === owners[0] && f.id !== Mail.folder && !(Mail.folder === -1 && Mail.query === "" && f.role === "inbox")
                                   && !["starred", "important", "all", "drafts", "sent"].includes(f.role))
            .map(f => ({name: f.name, keys: "", run: () => host.act("move", f.id, convs)})), qsTr("Move to which folder?"))
    }
    function showTimes(convs) {
        convs = convs ?? host.targets()
        if (convs.length === 0 || host.inOutbox) return
        start(host.laterTimes().map(t => ({name: t[0], keys: Mail.soon(t[1]), run: () => host.snooze(t[1], convs)})), qsTr("Snooze until when?"))
    }
    function run(i) { const e = found[i]; if (!e) return; close(); Qt.callLater(e.run) }

    parent: QQC2.Overlay.overlay
    x: Math.round((parent.width - width) / 2)
    y: Math.round(parent.height * 0.12)
    width: Math.min(560, parent.width - 60)
    height: Math.min(460, parent.height * 0.75)
    modal: true
    padding: Kirigami.Units.smallSpacing
    ColumnLayout {
        anchors.fill: parent
        QQC2.TextField {
            id: box
            objectName: "paletteBox"
            Layout.fillWidth: true
            placeholderText: root.prompt
            onTextChanged: menu.currentIndex = 0
            onAccepted: root.run(menu.currentIndex)
            Keys.onDownPressed: menu.incrementCurrentIndex()
            Keys.onUpPressed: menu.decrementCurrentIndex()
        }
        ListView {
            id: menu
            Layout.fillWidth: true
            Layout.fillHeight: true
            clip: true
            boundsBehavior: Flickable.StopAtBounds
            model: root.found
            QQC2.ScrollBar.vertical: QQC2.ScrollBar { id: bar }
            delegate: ListRow {
                required property var modelData
                required property int index
                width: ListView.view.width - (bar.visible ? bar.width : 0)
                highlighted: ListView.isCurrentItem
                onClicked: root.run(index)
                contentItem: RowLayout {
                    QQC2.Label { Layout.fillWidth: true; text: modelData.name; elide: Text.ElideRight }
                    QQC2.Label { text: modelData.keys; opacity: 0.7; font: Kirigami.Theme.smallFont }
                }
            }
        }
    }
}
