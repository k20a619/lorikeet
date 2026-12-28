import QtQuick
import QtQuick.Controls as QQC2
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

Rectangle {
    id: root
    Kirigami.Theme.colorSet: Kirigami.Theme.View
    Kirigami.Theme.inherit: false
    color: Kirigami.Theme.backgroundColor

    property double wanted: -1
    property var mail: null
    property string error: ""
    property string notice: ""
    property string savedPath: ""
    property bool imagesShown: false
    readonly property bool isHtml: !!mail && mail.html !== ""
    readonly property bool hasRemote: isHtml && /(src|background)\s*=\s*["']?\s*https?:|url\(\s*["']?https?:/i.test(mail.html)

    property double conv: -1
    property var parts: []          // every message of the conversation, oldest first
    property string summary: ""
    property string helper: ""
    property bool thinking: false
    property bool starred: false
    property bool seen: true
    property bool inTrash: false
    property string account: "" // whose mail this is, when there are several accounts
    // The toolbar keeps its most used names as text for as long as they fit.
    readonly property bool roomy: width >= 800
    readonly property bool wide: width >= 560
    readonly property bool tight: width < 430
    property var snoozeTimes
    readonly property bool typing: hint.visible
    signal command(string name, var arg)
    signal say(string text)

    function open(row) {
        if (row.conv === conv && mail) return
        clear()
        conv = row.conv
        load(row.id)
        fetchParts()
    }
    // From a notification, where only the message is known.
    function openMessage(id) {
        clear()
        load(id)
    }
    function clear() {
        conv = -1; parts = []; summary = ""; thinking = false; mail = null; wanted = -1; error = ""; notice = ""
        hint.visible = false
    }
    function load(id) {
        wanted = id
        error = ""
        Mail.call("message", {message: id}, (message, e) => {
            if (id !== root.wanted) return // the reader has moved on
            if (e) { root.mail = null; root.error = e } else root.present(message)
        })
    }
    function present(message) {
        if (conv < 0) { conv = message.conv; fetchParts() }
        imagesShown = Mail.settings.alwaysImages ?? false
        notice = ""
        mail = message
        if (isHtml) {
            web.active = true
            draw()
        } else {
            body.contentItem.contentY = 0
        }
    }
    function draw() { web.item?.show(mail.html, imagesShown) }
    function saveFile(index) {
        notice = qsTr("Saving…")
        savedPath = ""
        Mail.call("save", {message: mail.id, index: index}, (r, e) => {
            root.savedPath = e ? "" : r.path
            root.notice = e || qsTr("Saved to %1").arg(r.path)
        })
    }
    function fetchParts() {
        const c = conv
        if (c < 0) return
        Mail.call("conversation", {conv: c}, (rows, e) => {
            if (e || c !== root.conv) return
            // A new answer to the open conversation is shown straight away.
            const newest = rows[rows.length - 1]
            const grew = root.parts.length > 0 && rows.length > root.parts.length && root.wanted === root.parts[root.parts.length - 1].id
            root.parts = rows
            if (grew) root.load(newest.id)
        })
    }
    function stepPart(by) {
        const at = parts.findIndex(m => m.id === wanted)
        const next = parts[at + by]
        if (at >= 0 && next) { load(next.id); strip.positionViewAtIndex(at + by, ListView.Contain) }
    }
    function assist(kind, text, done) {
        if (conv < 0 || thinking) return
        thinking = true
        const c = conv
        Mail.call("assist", {conv: c, kind: kind, hint: text}, (r, e) => {
            if (c !== root.conv) return
            root.thinking = false
            if (e) root.say(e); else done(r)
        })
    }
    function summarise() { assist("summary", "", r => { summary = r.text; helper = r.model }) }
    function draftReply() { if (mail) { hint.visible = true; hintText.clear(); hintText.forceActiveFocus() } }
    function writeReply(text) {
        hint.visible = false
        const id = mail.id
        assist("reply", text, r => Mail.call("reply", {message: id, mode: "reply"}, (d, e) => {
            if (e) { root.say(e); return }
            d.draft.body = r.text
            root.command("compose", d.draft)
        }))
    }
    function unsubscribe() {
        if (!mail?.canUnsubscribe) return
        Mail.call("unsubscribe", {message: mail.id}, (r, e) => {
            if (e) root.say(e)
            else if (r.url) { Mail.openLink(r.url); root.say(qsTr("Finish unsubscribing in your browser")) }
            else root.say(qsTr("Unsubscribed from %1").arg(root.mail?.fromName || root.mail?.fromAddr || ""))
        })
    }
    function showImages() {
        if (!hasRemote || imagesShown) return
        imagesShown = true
        draw()
    }

    Connections {
        target: Mail
        function onFoldersChanged() { root.fetchParts() }
    }

    Kirigami.PlaceholderMessage {
        anchors.centerIn: parent
        width: parent.width - 80
        visible: !root.mail
        text: root.error || (root.wanted >= 0 ? "" : qsTr("Pick a message to read"))
        explanation: root.error || root.wanted >= 0 ? "" : qsTr("J and K move through the list, E archives, R replies. Ctrl+K shows every command.")
        helpfulAction: Kirigami.Action {
            enabled: root.error !== ""
            visible: enabled
            text: qsTr("Try again")
            onTriggered: root.load(root.wanted)
        }
    }

    ColumnLayout {
        anchors.fill: parent
        visible: !!root.mail
        spacing: 0

        RowLayout {
            Layout.fillWidth: true
            Layout.margins: Kirigami.Units.smallSpacing
            spacing: 0
            component Tool: QQC2.ToolButton {
                property string key
                display: QQC2.AbstractButton.IconOnly
                QQC2.ToolTip.visible: hovered
                QQC2.ToolTip.delay: 400
                QQC2.ToolTip.text: key ? text + " (" + key + ")" : text
            }
            component Entry: QQC2.MenuItem { height: visible ? implicitHeight : 0 }
            Tool { icon.name: "mail-reply-sender"; text: qsTr("Reply"); key: "R"; display: QQC2.AbstractButton.TextBesideIcon; onClicked: root.command("reply", "reply") }
            Tool { visible: !root.tight; icon.name: "mail-reply-all"; text: qsTr("Reply all"); key: "A"; display: root.roomy ? QQC2.AbstractButton.TextBesideIcon : QQC2.AbstractButton.IconOnly; onClicked: root.command("reply", "all") }
            Tool { visible: !root.tight; icon.name: "mail-forward"; text: qsTr("Forward"); key: "F"; display: root.roomy ? QQC2.AbstractButton.TextBesideIcon : QQC2.AbstractButton.IconOnly; onClicked: root.command("reply", "forward") }
            QQC2.ToolSeparator {}
            Tool { visible: !root.inTrash; icon.name: "archive-insert"; text: qsTr("Archive"); key: "E"; display: root.wide ? QQC2.AbstractButton.TextBesideIcon : QQC2.AbstractButton.IconOnly; onClicked: root.command("archive", null) }
            Tool { visible: root.inTrash; icon.name: "mail-folder-inbox"; text: qsTr("Move to Inbox"); key: "Shift+I"; display: root.wide ? QQC2.AbstractButton.TextBesideIcon : QQC2.AbstractButton.IconOnly; onClicked: root.command("inbox", null) }
            Tool { visible: !root.inTrash; icon.name: "edit-delete"; text: qsTr("Delete"); key: "#"; display: root.wide ? QQC2.AbstractButton.TextBesideIcon : QQC2.AbstractButton.IconOnly; onClicked: root.command("trash", null) }
            Tool {
                icon.name: "clock"; text: qsTr("Snooze"); key: "H"
                onClicked: { times.model = root.snoozeTimes(); snoozeMenu.popup() }
                QQC2.Menu {
                    id: snoozeMenu
                    Instantiator {
                        id: times
                        model: []
                        QQC2.MenuItem { required property var modelData; text: modelData[0]; onTriggered: root.command("snooze", modelData[1]) }
                        onObjectAdded: (i, item) => snoozeMenu.insertItem(i, item)
                        onObjectRemoved: (i, item) => snoozeMenu.removeItem(item)
                    }
                }
            }
            Tool { icon.name: root.starred ? "starred-symbolic" : "non-starred-symbolic"; text: root.starred ? qsTr("Remove star") : qsTr("Star"); key: "S"; onClicked: root.command(root.starred ? "unstar" : "star", null) }
            Item { Layout.fillWidth: true }
            QQC2.BusyIndicator { running: root.thinking; visible: running; implicitHeight: Kirigami.Units.iconSizes.smallMedium; implicitWidth: implicitHeight }
            Tool {
                icon.name: "tools-wizard"; text: qsTr("Local AI")
                enabled: !root.thinking
                display: root.wide ? QQC2.AbstractButton.TextBesideIcon : QQC2.AbstractButton.IconOnly
                onClicked: helpers.popup(this, 0, height)
                QQC2.Menu {
                    id: helpers
                    QQC2.MenuItem { icon.name: "view-list-text"; text: qsTr("Summarise"); onTriggered: root.summarise() }
                    QQC2.MenuItem { icon.name: "document-edit"; text: qsTr("Draft a reply…"); onTriggered: root.draftReply() }
                }
            }
            Tool {
                icon.name: "overflow-menu"; text: qsTr("More")
                onClicked: more.popup(this, 0, height)
                QQC2.Menu {
                    id: more
                    Entry { visible: root.tight; icon.name: "mail-reply-all"; text: qsTr("Reply all"); onTriggered: root.command("reply", "all") }
                    Entry { visible: root.tight; icon.name: "mail-forward"; text: qsTr("Forward"); onTriggered: root.command("reply", "forward") }
                    Entry { visible: !root.wide && !!root.mail?.canUnsubscribe; icon.name: "news-unsubscribe"; text: qsTr("Unsubscribe…"); onTriggered: root.command("unsubscribe", null) }
                    Entry { icon.name: root.seen ? "mail-mark-unread" : "mail-mark-read"; text: root.seen ? qsTr("Mark as unread") : qsTr("Mark as read"); onTriggered: root.command(root.seen ? "unread" : "read", null) }
                    Entry { icon.name: "folder"; text: qsTr("Move to folder…"); onTriggered: root.command("folder", null) }
                    Entry { icon.name: "mail-mark-junk"; text: qsTr("Mark as spam"); onTriggered: root.command("spam", null) }
                }
            }
        }
        RowLayout {
            id: hint
            visible: false
            Layout.fillWidth: true
            Layout.leftMargin: Kirigami.Units.gridUnit
            Layout.rightMargin: Kirigami.Units.gridUnit
            QQC2.TextField {
                id: hintText
                Layout.fillWidth: true
                placeholderText: qsTr("What should the reply say? Leave empty to let it decide")
                onAccepted: root.writeReply(text)
                Keys.onEscapePressed: hint.visible = false
            }
            QQC2.Button { text: qsTr("Write"); onClicked: root.writeReply(hintText.text) }
        }
        Kirigami.Separator { Layout.fillWidth: true }

        // Earlier messages in the conversation, one line each.
        ListView {
            id: strip
            Layout.fillWidth: true
            Layout.preferredHeight: Math.min(count, 5) * Kirigami.Units.gridUnit * 1.7
            visible: count > 1
            clip: true
            boundsBehavior: Flickable.StopAtBounds
            model: root.parts
            onCountChanged: positionViewAtEnd()
            QQC2.ScrollBar.vertical: QQC2.ScrollBar {}
            delegate: ListRow {
                required property var modelData
                width: ListView.view.width
                height: Kirigami.Units.gridUnit * 1.7
                highlighted: modelData.id === root.wanted
                onClicked: root.load(modelData.id)
                contentItem: RowLayout {
                    QQC2.Label { text: modelData.fromName || modelData.fromAddr; textFormat: Text.PlainText; font.bold: !modelData.seen; elide: Text.ElideRight; Layout.preferredWidth: Kirigami.Units.gridUnit * 8 }
                    QQC2.Label { Layout.fillWidth: true; text: modelData.snippet; textFormat: Text.PlainText; maximumLineCount: 1; elide: Text.ElideRight; opacity: 0.7 }
                    QQC2.Label { text: Mail.when(modelData.date); font: Kirigami.Theme.smallFont; opacity: 0.7 }
                }
            }
        }
        Kirigami.Separator { Layout.fillWidth: true; visible: strip.visible }

        ColumnLayout {
            Layout.fillWidth: true
            Layout.margins: Kirigami.Units.gridUnit
            spacing: Kirigami.Units.smallSpacing
            Kirigami.SelectableLabel {
                Layout.fillWidth: true
                text: root.mail?.subject || qsTr("(no subject)")
                textFormat: Text.PlainText
                wrapMode: Text.Wrap
                font.pointSize: Kirigami.Theme.defaultFont.pointSize * 1.45
                font.weight: Font.DemiBold
            }
            RowLayout {
                Layout.fillWidth: true
                AddressText {
                    objectName: "fromLine"
                    Layout.fillWidth: true
                    Layout.minimumWidth: Kirigami.Units.gridUnit * 6
                    // The real address is always visible, because display names are easy to fake.
                    text: root.mail ? (root.mail.fromName ? root.mail.fromName + "  <" + root.mail.fromAddr + ">" : root.mail.fromAddr) : ""
                }
                QQC2.Button {
                    visible: root.wide && !!root.mail?.canUnsubscribe
                    text: qsTr("Unsubscribe…")
                    onClicked: root.command("unsubscribe", null)
                    QQC2.ToolTip.visible: hovered
                    QQC2.ToolTip.text: qsTr("Stop getting this newsletter (Shift+U)")
                }
                QQC2.Label {
                    text: root.mail ? Mail.when(root.mail.date, root.wide) : ""
                    opacity: 0.7
                }
            }
            RowLayout {
                Layout.fillWidth: true
                visible: recipients.text !== "" || root.account !== ""
                AddressText {
                    id: recipients
                    objectName: "toLine"
                    property bool open: false
                    readonly property real folded: Math.ceil(contentHeight / Math.max(1, lineCount) * 2)
                    Layout.fillWidth: true
                    Layout.alignment: Qt.AlignTop
                    // A long list of people would push the message off the screen.
                    Layout.preferredHeight: open ? contentHeight : Math.min(contentHeight, folded)
                    clip: !open
                    text: root.mail?.to ? qsTr("To %1").arg(root.mail.to) : ""
                    onTextChanged: open = false
                    opacity: 0.7
                }
                QQC2.ToolButton {
                    objectName: "allRecipients"
                    visible: recipients.lineCount > 2
                    Layout.alignment: Qt.AlignTop
                    text: recipients.open ? qsTr("Show fewer") : qsTr("Show all")
                    onClicked: recipients.open = !recipients.open
                }
                AddressText {
                    objectName: "receivedLine"
                    visible: root.account !== ""
                    Layout.maximumWidth: root.width / 2
                    Layout.alignment: Qt.AlignTop
                    text: qsTr("Received by %1").arg(root.account)
                    opacity: 0.7
                }
            }
            Flow {
                Layout.fillWidth: true
                visible: (root.mail?.files?.length ?? 0) > 0
                spacing: Kirigami.Units.smallSpacing
                Repeater {
                    model: root.mail?.files ?? []
                    QQC2.Button {
                        required property var modelData
                        icon.name: "mail-attachment"
                        text: modelData.name + "  " + Mail.size(modelData.size)
                        onClicked: root.saveFile(modelData.index)
                        QQC2.ToolTip.visible: hovered
                        QQC2.ToolTip.text: qsTr("Save to Downloads")
                    }
                }
            }
        }
        Rectangle {
            Layout.fillWidth: true
            Layout.leftMargin: Kirigami.Units.gridUnit
            Layout.rightMargin: Kirigami.Units.gridUnit
            Layout.bottomMargin: Kirigami.Units.largeSpacing
            visible: root.summary !== ""
            implicitHeight: digest.implicitHeight + Kirigami.Units.largeSpacing * 2
            radius: Kirigami.Units.cornerRadius
            color: Kirigami.Theme.alternateBackgroundColor
            ColumnLayout {
                id: digest
                anchors { left: parent.left; right: parent.right; top: parent.top; margins: Kirigami.Units.largeSpacing }
                Kirigami.SelectableLabel { Layout.fillWidth: true; text: root.summary; textFormat: Text.PlainText; wrapMode: Text.Wrap }
                QQC2.Label { text: qsTr("Written on this PC by %1. It can be wrong.").arg(root.helper); font: Kirigami.Theme.smallFont; opacity: 0.7 }
            }
        }
        Kirigami.InlineMessage {
            Layout.fillWidth: true
            Layout.leftMargin: Kirigami.Units.gridUnit
            Layout.rightMargin: Kirigami.Units.gridUnit
            Layout.bottomMargin: visible ? Kirigami.Units.largeSpacing : 0
            visible: root.notice !== ""
            text: root.notice
            actions: Kirigami.Action {
                visible: root.savedPath !== ""
                text: qsTr("Show in folder")
                onTriggered: Mail.showInFolder(root.savedPath)
            }
        }
        RowLayout {
            Layout.fillWidth: true
            Layout.leftMargin: Kirigami.Units.gridUnit
            Layout.rightMargin: Kirigami.Units.gridUnit
            Layout.bottomMargin: Kirigami.Units.largeSpacing
            visible: root.hasRemote && !root.imagesShown
            QQC2.Label {
                Layout.fillWidth: true
                text: qsTr("Online images are blocked, so the sender can't see that you opened this.")
                wrapMode: Text.Wrap
                opacity: 0.7
            }
            QQC2.Button { text: qsTr("Show images"); onClicked: root.showImages() }
        }
        Kirigami.Separator { Layout.fillWidth: true }

        QQC2.ScrollView {
            id: body
            Layout.fillWidth: true
            Layout.fillHeight: true
            visible: !root.isHtml
            QQC2.TextArea {
                id: words
                FontMetrics { id: letters; font: words.font }
                // Long lines are hard to follow, so text stops at about 75 characters.
                rightPadding: Math.max(padding, body.availableWidth - padding - letters.averageCharacterWidth * 75)
                readOnly: true
                selectByMouse: true
                activeFocusOnPress: false
                text: root.isHtml ? "" : (root.mail?.text ?? "")
                textFormat: TextEdit.PlainText
                font.pointSize: Kirigami.Theme.defaultFont.pointSize * (Mail.settings.textSize ?? 100) / 100
                wrapMode: TextEdit.Wrap
                background: null
                padding: Kirigami.Units.gridUnit
            }
        }
        Loader {
            id: web
            Layout.fillWidth: true
            Layout.fillHeight: true
            visible: root.isHtml
            active: false
            source: "HtmlView.qml"
            onLoaded: if (root.isHtml) root.draw()
        }
    }
    // The web view takes a moment to start, so it is warmed up once the window is on screen.
    Timer { interval: 700; running: true; onTriggered: web.active = true }
}
