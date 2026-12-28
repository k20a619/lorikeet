import QtCore
import QtQuick
import QtQuick.Controls as QQC2
import org.kde.kirigami as Kirigami

// One conversation in a window of its own. The main window does the work, so undo stays in one place.
QQC2.ApplicationWindow {
    id: root
    objectName: "message"
    width: size.width
    height: size.height
    minimumWidth: 420
    minimumHeight: 320
    visible: true
    title: reader.mail?.subject || qsTr("(no subject)")
    color: Kirigami.Theme.backgroundColor

    required property var host
    // Where it was opened from. The main window may show another folder by now.
    required property var view // null for a search
    required property string role
    readonly property alias conv: reader.conv
    readonly property bool inOutbox: false
    signal finished()

    Settings {
        id: size
        location: StandardPaths.writableLocation(StandardPaths.StateLocation) + "/window.ini"
        category: "message"
        property int width: 860
        property int height: 720
    }

    function load(mail) {
        reader.open(mail)
        const wait = Mail.settings.markReadAfter ?? 0 // seconds; below 0 means only by hand
        if (mail.seen || wait < 0) return
        readLater.interval = wait * 1000
        readLater.start()
    }
    Timer { id: readLater; onTriggered: root.act("read") }
    function refresh() { reader.fetchParts() }

    function targets() { return reader.conv >= 0 ? [reader.conv] : [] }
    function accountFor(conv) { return reader.mail?.account }
    function laterTimes() { return host.laterTimes() }
    function say(text) { reader.savedPath = ""; reader.notice = text }
    function act(action, dest) {
        if (reader.conv < 0) return
        host.act(action, dest, targets(), view ?? -1)
        if (!["read", "unread", "star", "unstar"].includes(action)) close()
    }
    function snooze(until) {
        if (reader.conv < 0) return
        host.snooze(until, targets(), true)
        close()
    }
    function pin(on) { host.pin(targets(), on) }
    function mute(on) {
        host.mute(targets(), on, view ?? -4)
        if (on) close()
    }
    function reply(mode) { host.reply(mode, reader.mail?.id) }
    function askUnsubscribe() { host.askUnsubscribe(reader, questions) }

    readonly property var commands: [
        {name: qsTr("Reply"), keys: ["R"], run: () => reply("reply")},
        {name: qsTr("Reply to all"), keys: ["A"], run: () => reply("all")},
        {name: qsTr("Forward"), keys: ["F"], run: () => reply("forward")},
        {name: qsTr("Archive"), keys: ["E"], run: () => act("archive")},
        {name: qsTr("Delete"), keys: ["#", "Del"], run: () => act("trash")},
        {name: qsTr("Snooze"), keys: ["H"], run: () => commandBox.showTimes()},
        {name: qsTr("Star or unstar"), keys: ["S"], run: () => act(reader.starred ? "unstar" : "star")},
        {name: qsTr("Mark read or unread"), keys: ["U"], run: () => act(reader.seen ? "unread" : "read")},
        {name: qsTr("Mark as spam"), keys: ["!"], run: () => act("spam")},
        {name: qsTr("Move to Inbox"), keys: ["Shift+I"], run: () => view === -2 ? snooze(0) : act("inbox")},
        {name: qsTr("Move to folder"), keys: ["V"], run: () => commandBox.showFolders()},
        {name: qsTr("Pin or unpin"), keys: ["Shift+P"], run: () => pin(!reader.pinned)},
        {name: qsTr("Mute or unmute"), keys: ["Shift+M"], run: () => mute(!reader.muted)},
        {name: qsTr("Block sender"), keys: [], run: () => host.askBlock(reader.mail, questions)},
        {name: qsTr("Find in message"), keys: ["Ctrl+F"], run: () => reader.find()},
        {name: qsTr("Print"), keys: ["Ctrl+P"], run: () => reader.printMail()},
        {name: qsTr("Scroll down"), keys: ["Space", "PgDown"], still: true, run: () => reader.scrollPage(1)},
        {name: qsTr("Scroll up"), keys: ["Shift+Space", "PgUp"], still: true, run: () => reader.scrollPage(-1)},
        {name: qsTr("Start of the message"), keys: ["Home"], still: true, run: () => reader.scrollTo(0)},
        {name: qsTr("End of the message"), keys: ["End"], still: true, run: () => reader.scrollTo(-1)},
        {name: qsTr("Next message in conversation"), keys: ["N"], run: () => reader.stepPart(1)},
        {name: qsTr("Previous message in conversation"), keys: ["P"], run: () => reader.stepPart(-1)},
        {name: qsTr("Summarise with local AI"), keys: ["M"], run: () => reader.summarise()},
        {name: qsTr("Draft a reply with local AI"), keys: ["Shift+R"], run: () => reader.draftReply()},
        {name: qsTr("Unsubscribe"), keys: ["Shift+U"], run: () => askUnsubscribe()},
        {name: qsTr("Show images"), keys: ["I"], run: () => reader.showImages()},
        {name: qsTr("All commands"), keys: ["Ctrl+K", "?"], run: () => commandBox.showCommands()},
        {name: qsTr("Close"), keys: ["Ctrl+W"], run: () => close()},
        {name: qsTr("Back"), keys: ["Esc"], run: () => { if (reader.previewing) reader.closePreview(); else close() }}
    ]
    readonly property bool typing: commandBox.visible || questions.busy || reader.typing
    // Space presses a button reached with Tab, and scrolls the message otherwise.
    readonly property bool onControl: activeFocusItem instanceof QQC2.AbstractButton && activeFocusItem.visualFocus
    Instantiator {
        model: root.commands
        Shortcut {
            required property var modelData
            sequences: modelData.keys
            enabled: !root.typing && !(modelData.still && root.onControl)
            onActivated: modelData.run()
        }
    }

    onClosing: {
        readLater.stop()
        if (visibility === Window.Windowed) { size.width = width; size.height = height }
        root.finished()
        root.destroy(200)
    }

    Reader {
        id: reader
        objectName: "messageReader"
        anchors.fill: parent
        focus: true
        // Older KDE styles give Delete to a hidden text menu too, and Qt then runs neither.
        Keys.onShortcutOverride: event => event.accepted = event.key === Qt.Key_Delete && !root.typing
        Keys.onDeletePressed: event => {
            event.accepted = !root.typing
            if (event.accepted) root.act("trash")
        }
        onCommand: (name, arg) => {
            if (name === "reply") root.reply(arg)
            else if (name === "snooze") root.snooze(arg)
            else if (name === "compose") root.host.compose(arg)
            else if (name === "folder") commandBox.showFolders()
            else if (name === "unsubscribe") root.askUnsubscribe()
            else if (name === "pin" || name === "unpin") root.pin(name === "pin")
            else if (name === "mute" || name === "unmute") root.mute(name === "mute")
            else if (name === "block") root.host.askBlock(reader.mail, questions)
            else if (name === "edit") { root.host.editDraft(arg); root.close() }
            else if (name === "answered") root.host.answered(arg)
            else root.act(name)
        }
        onSay: text => root.say(text)
        snoozeTimes: () => root.laterTimes()
        starred: parts.some(m => m.flagged)
        seen: parts.every(m => m.seen)
        pinned: parts.some(m => m.pinned)
        muted: parts.some(m => m.muted)
        inTrash: ["trash", "spam"].includes(root.role)
        inSpam: root.role === "spam"
        account: root.host.ownerOf(mail)
    }
    CommandBox { id: commandBox; host: root }
    FolderMenu { id: questions; host: root }
}
