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
    property bool inSpam: false
    property var coming: null       // the list's row for the message being opened
    property string account: "" // whose mail this is, when there are several accounts
    // The toolbar keeps its most used names as text for as long as they fit.
    readonly property bool roomy: width >= 800
    readonly property bool wide: width >= 560
    readonly property bool tight: width < 430
    property var snoozeTimes
    readonly property bool typing: hint.visible && hintText.activeFocus || finder.typing || tools.busy || fileMenu.visible
    property bool pinned: false
    property bool muted: false
    readonly property bool forged: (mail?.warnings ?? []).some(w => w.kind === "forged")
    readonly property string sender: (mail?.fromAddr ?? "").toLowerCase()
    readonly property var trusted: Mail.settings.imagesFrom ?? []
    // What to say about a sender who may not be who they seem.
    readonly property var cautions: {
        const order = ["forged", "name", "other", "reply"]
        const clean = t => String(t ?? "").replace(/[<>]/g, "") // it's the sender's text, and must not turn into markup
        return (mail?.warnings ?? []).slice().sort((a, b) => order.indexOf(a.kind) - order.indexOf(b.kind)).map(w =>
            w.kind === "forged" ? qsTr("The checks for %1 failed, so someone else may have sent this. Be careful with its links and files.").arg(clean(w.addr))
            : w.kind === "name" ? qsTr("The name shows %1, but this was sent from %2.").arg(clean(w.shown)).arg(clean(w.addr))
            : w.kind === "other" ? qsTr("You usually write to %1 at %2. This came from %3.").arg(clean(w.name)).arg(clean(w.usual)).arg(clean(w.addr))
            : qsTr("Your reply would go to %1, not to the sender.").arg(clean(w.addr)))
    }
    // The event card stands for an invitation's own unnamed part.
    readonly property var files: (mail?.files ?? []).filter(f => !(invitation.visible && /^text\/calendar/i.test(f.mime) && /^attachment-\d+$/.test(f.name)))
    property bool allFiles: false
    // Mail that brings no colours of its own takes the theme's.
    readonly property bool uncoloured: isHtml && !/bgcolor|background|(^|[^-\w])color\s*[:=]|<body[^>]*\stext\s*=/i.test(mail.html)
    signal command(string name, var arg)
    signal say(string text)

    function open(row) {
        if (row.conv === conv && mail) return
        clear()
        coming = row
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
        conv = -1; parts = []; summary = ""; stopThinking(); coming = null; mail = null; wanted = -1; error = ""; notice = ""
        finder.stop()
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
        imagesShown = false
        notice = ""
        savedPath = ""
        hovered = ""
        finder.stop()
        allFiles = false
        mail = message
        imagesShown = (Mail.settings.alwaysImages ?? false) || trusted.includes(sender) && !forged
        if (isHtml) {
            web.active = true
            draw()
        }
        body.contentItem.contentY = 0
    }
    function draw() {
        const edge = Kirigami.Units.gridUnit
        let style = "html{font-size:" + sent.fontInfo.pixelSize + "px}body{margin:" + edge + "px}img{max-width:calc(100vw - " + 2 * edge + "px)}"
        if (uncoloured) style += "html{background:" + Kirigami.Theme.backgroundColor + ";color:" + Kirigami.Theme.textColor + ";color-scheme:" + (Kirigami.Theme.backgroundColor.hslLightness < 0.5 ? "dark" : "light")
            + "}a,a:visited{color:" + Kirigami.Theme.linkColor + "}"
        web.item?.show(mail.html, imagesShown, style)
    }
    // ---- moving through the message
    readonly property real offset: isHtml ? web.item?.at ?? 0 : body.contentItem.contentY
    function scrollTo(y) { // below 0 is the end
        if (previewing) { tools.scrollTo(y); return }
        if (!mail) return
        if (isHtml) { web.item?.scrollTo(y); return }
        const f = body.contentItem, last = Math.max(0, f.contentHeight - f.height)
        glide.stop()
        f.contentY = y < 0 ? last : Math.min(y, last)
    }
    function scrollPage(by) {
        if (previewing) { tools.scrollPage(by); return }
        if (!mail) return
        if (isHtml) { web.item?.scrollBy(by * 0.9); return }
        const f = body.contentItem, last = Math.max(0, f.contentHeight - f.height)
        const from = glide.running ? glide.to : f.contentY
        glide.stop()
        glide.to = Math.max(0, Math.min(last, from + by * f.height * 0.9))
        glide.start()
    }
    NumberAnimation { id: glide; target: body.contentItem; property: "contentY"; duration: Kirigami.Units.longDuration; easing.type: Easing.OutCubic }
    // Tab can reach something above the message that has been scrolled away.
    Connections {
        target: root.Window.window
        function onActiveFocusItemChanged() {
            const item = root.Window.window.activeFocusItem
            for (let i = item; i; i = i.parent) if (i === header) {
                const y = item.mapToItem(header, 0, 0).y
                if (y < root.offset || y + item.height > root.offset + area.height) root.scrollTo(Math.max(0, y - Kirigami.Units.gridUnit * 2))
                return
            }
        }
    }
    // Plain text with its web addresses turned into links.
    function linked(text) {
        text = text.replace(/\r\n?/g, "\n")
        const safe = t => t.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;")
        let out = "", at = 0
        text.replace(/\b(?:https?:\/\/|www\.)[^\s<>"]+/gi, (all, index) => {
            let url = all.replace(/[.,;:!?'*_]+$/, "")
            while (/[)\]]$/.test(url) && url.split("(").length + url.split("[").length < url.split(")").length + url.split("]").length) url = url.slice(0, -1).replace(/[.,;:!?'*_]+$/, "")
            out += safe(text.slice(at, index)) + '<a style="color:' + Kirigami.Theme.linkColor + '" href="' + safe(/^www/i.test(url) ? "https://" + url : url) + '">' + safe(url) + "</a>"
            at = index + url.length
        })
        return at === 0 ? "" : '<p style="margin:0;white-space:pre-wrap">' + out + safe(text.slice(at)) + "</p>"
    }
    readonly property string rich: mail && !isHtml && mail.text.length < 300000 ? linked(mail.text) : ""
    // The part of an address that says whose site it is stands out; anything can be put in front of it.
    function plainly(link) {
        const safe = t => t.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;")
        const m = /^([a-z][\w+.-]*:\/\/(?:[^\/?#]*@)?)([^\/?#:@]+)(.*)$/i.exec(link)
        if (!m) return safe(link)
        const names = m[2].split("."), n = names.length
        const keep = /^[\d.]+$/.test(m[2]) ? n : n > 2 && names[n - 1].length === 2 && names[n - 2].length <= 3 ? 3 : 2
        return safe(m[1] + names.slice(0, -keep).map(p => p + ".").join("")) + "<b>" + safe(names.slice(-keep).join(".")) + "</b>" + safe(m[3])
    }
    property string hovered: "" // the link under the pointer
    readonly property alias previewing: tools.previewing
    function closePreview() { tools.closePreview() }
    function find() { if (mail) { closePreview(); finder.start() } }
    function printMail() { if (mail) tools.printMail() }
    function alwaysImages() { Mail.saveSettings({imagesFrom: trusted.filter(a => a !== sender).concat([sender])}); showImages() }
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
    property string task: "" // what the local AI is doing
    property double ticket: 0
    function assist(kind, text, done) {
        if (conv < 0 || thinking) return
        thinking = true
        task = kind
        const c = conv, n = ticket = Date.now()
        Mail.call("assist", {conv: c, kind: kind, hint: text, ticket: n}, (r, e) => {
            if (c !== root.conv || n !== root.ticket) return
            root.thinking = false
            if (e) root.say(e); else done(r)
        })
    }
    function stopThinking() {
        if (thinking) Mail.call("cancel_assist", {ticket: ticket})
        ticket = 0
        thinking = false
    }
    function summarise() { assist("summary", "", r => { summary = r.text; helper = r.model; scrollTo(0) }) }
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
        visible: !root.mail && (root.error !== "" || root.wanted < 0)
        text: root.error || qsTr("Pick a message to read")
        explanation: root.error ? "" : qsTr("J and K move through the list, E archives, R replies. Ctrl+K shows every command.")
        helpfulAction: Kirigami.Action {
            enabled: root.error !== ""
            visible: enabled
            text: qsTr("Try again")
            onTriggered: root.load(root.wanted)
        }
    }

    // While it opens: what the list already knows, and a sign of life if it takes a while.
    Column {
        objectName: "opening"
        anchors { left: parent.left; right: parent.right; top: parent.top; margins: Kirigami.Units.gridUnit }
        visible: !root.mail && root.error === "" && root.wanted >= 0
        spacing: Kirigami.Units.smallSpacing
        onVisibleChanged: { slow.visible = false; if (visible) patience.restart(); else patience.stop() }
        Timer { id: patience; interval: 400; onTriggered: slow.visible = true }
        QQC2.Label { width: parent.width; text: root.coming?.subject ?? ""; visible: text !== ""; textFormat: Text.PlainText; wrapMode: Text.Wrap; font.pointSize: Kirigami.Theme.defaultFont.pointSize * 1.45; font.weight: Font.DemiBold }
        QQC2.Label { width: parent.width; text: root.coming?.fromName || root.coming?.fromAddr || ""; visible: text !== ""; textFormat: Text.PlainText; elide: Text.ElideRight }
        Row {
            id: slow
            visible: false
            topPadding: Kirigami.Units.largeSpacing
            spacing: Kirigami.Units.largeSpacing
            QQC2.BusyIndicator { running: slow.visible; width: Kirigami.Units.iconSizes.smallMedium; height: width; Accessible.ignored: true }
            QQC2.Label { text: qsTr("Opening the message…"); height: Kirigami.Units.iconSizes.smallMedium; verticalAlignment: Text.AlignVCenter; Accessible.role: Accessible.StaticText; Accessible.name: text }
        }
    }

    ColumnLayout {
        anchors.fill: parent
        visible: !!root.mail
        spacing: 0

        RowLayout {
            id: toolRow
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
            component Entry: QQC2.MenuItem {
                id: entry
                property string key
                height: visible ? implicitHeight : 0
                rightPadding: padding + (key ? hintKey.implicitWidth + Kirigami.Units.gridUnit : 0)
                QQC2.Label {
                    id: hintKey
                    anchors { right: parent.right; rightMargin: Kirigami.Units.largeSpacing; verticalCenter: parent.verticalCenter }
                    text: entry.key
                    opacity: 0.7
                    Accessible.ignored: true
                }
            }
            Tool { icon.name: "mail-reply-sender"; text: qsTr("Reply"); key: "R"; display: QQC2.AbstractButton.TextBesideIcon; onClicked: root.command("reply", "reply") }
            Tool { visible: !root.tight; icon.name: "mail-reply-all"; text: qsTr("Reply all"); key: "A"; display: root.roomy ? QQC2.AbstractButton.TextBesideIcon : QQC2.AbstractButton.IconOnly; onClicked: root.command("reply", "all") }
            Tool { visible: !root.tight; icon.name: "mail-forward"; text: qsTr("Forward"); key: "F"; display: root.roomy ? QQC2.AbstractButton.TextBesideIcon : QQC2.AbstractButton.IconOnly; onClicked: root.command("reply", "forward") }
            QQC2.ToolSeparator {}
            Tool { visible: !root.inTrash; icon.name: "archive-insert"; text: qsTr("Archive"); key: "E"; display: root.wide ? QQC2.AbstractButton.TextBesideIcon : QQC2.AbstractButton.IconOnly; onClicked: root.command("archive", null) }
            Tool { visible: root.inTrash; icon.name: "mail-folder-inbox"; text: root.inSpam ? qsTr("Not spam") : qsTr("Move to Inbox"); key: "Shift+I"; display: root.wide ? QQC2.AbstractButton.TextBesideIcon : QQC2.AbstractButton.IconOnly; onClicked: root.command("inbox", null) }
            Tool { visible: !root.inTrash; icon.name: "edit-delete"; text: qsTr("Delete"); key: "Del"; display: root.wide ? QQC2.AbstractButton.TextBesideIcon : QQC2.AbstractButton.IconOnly; onClicked: root.command("trash", null) }
            Tool {
                icon.name: "clock"; text: qsTr("Snooze"); key: "H"; display: root.wide ? QQC2.AbstractButton.TextBesideIcon : QQC2.AbstractButton.IconOnly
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
            Tool {
                icon.name: "tools-wizard"; text: qsTr("Local AI")
                enabled: !root.thinking
                display: root.roomy ? QQC2.AbstractButton.TextBesideIcon : QQC2.AbstractButton.IconOnly
                onClicked: helpers.popup(this, 0, height)
                QQC2.Menu {
                    id: helpers
                    Entry { icon.name: "view-list-text"; text: qsTr("Summarise"); key: "M"; onTriggered: root.summarise() }
                    Entry { icon.name: "document-edit"; text: qsTr("Draft a reply…"); key: "Shift+R"; onTriggered: root.draftReply() }
                }
            }
            Tool {
                icon.name: "overflow-menu"; text: qsTr("More")
                onClicked: more.popup(this, 0, height)
                QQC2.Menu {
                    id: more
                    Entry { visible: root.tight; icon.name: "mail-reply-all"; text: qsTr("Reply all"); key: "A"; onTriggered: root.command("reply", "all") }
                    Entry { visible: root.tight; icon.name: "mail-forward"; text: qsTr("Forward"); key: "F"; onTriggered: root.command("reply", "forward") }
                    Entry { visible: !root.wide && !!root.mail?.canUnsubscribe; icon.name: "news-unsubscribe"; text: qsTr("Unsubscribe…"); key: "Shift+U"; onTriggered: root.command("unsubscribe", null) }
                    Entry { icon.name: root.seen ? "mail-mark-unread" : "mail-mark-read"; text: root.seen ? qsTr("Mark as unread") : qsTr("Mark as read"); key: "U"; onTriggered: root.command(root.seen ? "unread" : "read", null) }
                    Entry { icon.name: "folder"; text: qsTr("Move to folder…"); key: "V"; onTriggered: root.command("folder", null) }
                    Entry { icon.name: "pin"; text: root.pinned ? qsTr("Unpin") : qsTr("Pin to the top"); key: "Shift+P"; onTriggered: root.command(root.pinned ? "unpin" : "pin", null) }
                    Entry { icon.name: root.muted ? "notifications" : "notifications-disabled"; text: root.muted ? qsTr("Stop muting") : qsTr("Mute conversation"); key: "Shift+M"; onTriggered: root.command(root.muted ? "unmute" : "mute", null) }
                    Entry { visible: !root.inSpam; icon.name: "mail-mark-junk"; text: qsTr("Mark as spam"); key: "!"; onTriggered: root.command("spam", null) }
                    Entry { icon.name: "im-ban-user"; text: qsTr("Block sender…"); onTriggered: root.command("block", null) }
                    QQC2.MenuSeparator {}
                    Entry { icon.name: "edit-find"; text: qsTr("Find in message"); key: "Ctrl+F"; onTriggered: root.find() }
                    Entry { icon.name: "document-print"; text: qsTr("Print…"); key: "Ctrl+P"; onTriggered: tools.printMail() }
                    Entry { icon.name: "document-export"; text: qsTr("Save as PDF…"); onTriggered: tools.savePdf() }
                    Entry { icon.name: "document-save-as"; text: qsTr("Save as email file…"); onTriggered: tools.exportMail() }
                    Entry { icon.name: "code-context"; text: qsTr("Show headers"); onTriggered: tools.headers() }
                }
            }
        }
        RowLayout {
            id: hint
            visible: false
            onVisibleChanged: if (!visible && hintText.activeFocus) root.forceActiveFocus()
            Layout.fillWidth: true
            Layout.leftMargin: Kirigami.Units.gridUnit
            Layout.rightMargin: Kirigami.Units.gridUnit
            QQC2.TextField {
                id: hintText
                Layout.fillWidth: true
                placeholderText: qsTr("What should the reply say? Leave empty and the local AI decides")
                Accessible.name: qsTr("What the reply should say")
                onAccepted: root.writeReply(text)
                Keys.onEscapePressed: hint.visible = false
            }
            QQC2.Button { text: qsTr("Write"); onClicked: root.writeReply(hintText.text) }
        }
        RowLayout {
            objectName: "thinkingBar"
            visible: root.thinking
            Layout.fillWidth: true
            Layout.leftMargin: Kirigami.Units.gridUnit
            Layout.rightMargin: Kirigami.Units.gridUnit
            Layout.bottomMargin: Kirigami.Units.smallSpacing
            QQC2.BusyIndicator { running: root.thinking; implicitHeight: Kirigami.Units.iconSizes.smallMedium; implicitWidth: implicitHeight; Accessible.ignored: true }
            QQC2.Label { Layout.fillWidth: true; elide: Text.ElideRight; text: root.task === "reply" ? qsTr("The local AI is writing a reply…") : qsTr("The local AI is summarising…") }
            QQC2.Button { objectName: "stopThinking"; text: qsTr("Cancel"); onClicked: root.stopThinking() }
        }
        FindBar {
            id: finder
            Layout.fillWidth: true
            Layout.leftMargin: Kirigami.Units.gridUnit
            Layout.rightMargin: Kirigami.Units.gridUnit
            Layout.topMargin: Kirigami.Units.smallSpacing
            Layout.bottomMargin: Kirigami.Units.smallSpacing
            sheet: root.isHtml ? web.item : null
            plain: root.isHtml ? null : words
            next: root
            onReveal: position => {
                const flick = body.contentItem, at = words.positionToRectangle(position)
                if (at.y < flick.contentY || at.y + at.height > flick.contentY + flick.height)
                    flick.contentY = Math.max(0, Math.min(at.y - flick.height / 3, flick.contentHeight - flick.height))
            }
        }
        Kirigami.Separator { Layout.fillWidth: true }

        // Only what is above stays put. The message fills the rest, and what is known about it lies over
        // an empty stretch at its top and moves along with it.
        Item {
            id: area
            Layout.fillWidth: true
            Layout.fillHeight: true
            clip: true
            QQC2.ScrollView {
                id: body
                anchors.fill: parent
                visible: !root.isHtml
                onHeightChanged: Qt.callLater(finder.again)
                QQC2.TextArea {
                    id: words
                    FontMetrics { id: letters; font: words.font }
                    // Long lines are hard to follow, so text stops at about 75 characters.
                    rightPadding: Math.max(padding, body.availableWidth - padding - letters.averageCharacterWidth * 75)
                    readOnly: true
                    selectByMouse: true
                    persistentSelection: true
                    // Older Qt lets text that has the keyboard swallow J, E and the rest, so it never takes it.
                    activeFocusOnPress: false
                    Shortcut { sequences: [StandardKey.Copy]; enabled: !root.isHtml && words.selectedText !== "" && !words.activeFocus && !root.typing; onActivated: words.copy() }
                    text: root.isHtml ? "" : root.rich || (root.mail?.text ?? "")
                    textFormat: root.rich ? TextEdit.RichText : TextEdit.PlainText
                    onLinkActivated: link => tools.follow(link)
                    onLinkHovered: link => root.hovered = link
                    font.pointSize: Kirigami.Theme.defaultFont.pointSize * (Mail.settings.textSize ?? 100) / 100
                    wrapMode: TextEdit.Wrap
                    background: null
                    padding: Kirigami.Units.gridUnit
                    topPadding: header.height + padding
                }
            }
            Loader {
                id: web
                anchors.fill: parent
                visible: root.isHtml
                active: false
                source: "HtmlView.qml"
                onLoaded: if (root.isHtml) root.draw()
                Binding { target: web.item; property: "room"; value: header.height }
                Binding { target: web.item; property: "paper"; value: root.uncoloured ? Kirigami.Theme.backgroundColor : "white" }
                Connections {
                    target: web.item
                    function onFollowed(link) { tools.follow(link) }
                    function onLinkHovered(link) { root.hovered = link.toString() }
                }
            }
            Rectangle {
                id: header
                objectName: "about"
                y: -root.offset
                width: root.isHtml ? area.width - (web.item && web.item.contentsSize.height > web.item.height + 1 ? 15 : 0) : body.availableWidth // the page draws its own scroll bar
                height: facts.implicitHeight
                color: Kirigami.Theme.backgroundColor
                ColumnLayout {
                    id: facts
                    width: parent.width
                    spacing: 0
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
                            rightPadding: leftPadding + (strip.count > 5 ? strip.QQC2.ScrollBar.vertical.width : 0)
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
                                id: sent
                                text: root.mail ? Mail.when(root.mail.date, root.wide) : ""
                                opacity: 0.7
                            }
                        }
                        GridLayout {
                            Layout.fillWidth: true
                            columns: root.wide ? 3 : 2
                            rowSpacing: Kirigami.Units.smallSpacing
                            visible: recipients.text !== "" || received.visible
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
                                id: received
                                objectName: "receivedLine"
                                // Not when the line beside it starts with the same address.
                                visible: root.account !== "" && !(root.mail?.to ?? "").slice(0, 60).toLowerCase().includes(root.account.toLowerCase())
                                Layout.maximumWidth: root.wide ? root.width / 2 : root.width
                                Layout.alignment: Qt.AlignTop
                                text: qsTr("Received by %1").arg(root.account)
                                opacity: 0.7
                            }
                        }
                        Flow {
                            Layout.fillWidth: true
                            visible: root.files.length > 0
                            spacing: Kirigami.Units.smallSpacing
                            FontMetrics { id: fileFont; font: Kirigami.Theme.defaultFont }
                            Repeater {
                                model: root.allFiles || root.files.length <= 5 ? root.files : root.files.slice(0, 3)
                                Row {
                                    id: chip
                                    objectName: "fileChip"
                                    required property var modelData
                                    readonly property string size: Mail.size(modelData.size)
                                    function more() { fileMenu.show(modelData, fileButton, Qt.point(0, fileButton.height)) }
                                    QQC2.Button {
                                        id: fileButton
                                        icon.name: "mail-attachment"
                                        // The start of a name and its ending say the most, so a long one loses its middle.
                                        text: fileFont.elidedText(chip.modelData.name, Qt.ElideMiddle, Math.max(60, header.width - Kirigami.Units.gridUnit * 8 - fileFont.advanceWidth(chip.size))) + "  " + chip.size
                                        Accessible.name: chip.modelData.name + ", " + chip.size
                                        onClicked: tools.canPreview(chip.modelData) ? tools.preview(chip.modelData) : tools.open(chip.modelData)
                                        Keys.onMenuPressed: chip.more()
                                        Keys.onDownPressed: chip.more()
                                        TapHandler { acceptedButtons: Qt.RightButton; onTapped: point => fileMenu.show(chip.modelData, parent, point.position) }
                                        QQC2.ToolTip.visible: hovered
                                        QQC2.ToolTip.text: (tools.canPreview(chip.modelData) ? qsTr("Preview %1") : qsTr("Open %1")).arg(chip.modelData.name)
                                    }
                                    QQC2.ToolButton {
                                        height: fileButton.height
                                        icon.name: "go-down-symbolic"
                                        display: QQC2.AbstractButton.IconOnly
                                        focusPolicy: Qt.ClickFocus // from the keyboard, Down on the file opens the same menu
                                        text: qsTr("More for %1").arg(chip.modelData.name)
                                        onClicked: chip.more()
                                        QQC2.ToolTip.visible: hovered
                                        QQC2.ToolTip.text: qsTr("Open or save (Down)")
                                    }
                                }
                            }
                            QQC2.Button {
                                objectName: "moreFiles"
                                visible: root.files.length > 5
                                text: root.allFiles ? qsTr("Show fewer") : qsTr("Show all %1 files").arg(root.files.length)
                                onClicked: root.allFiles = !root.allFiles
                            }
                            QQC2.Button {
                                visible: root.files.length > 1
                                icon.name: "document-save-all"
                                text: qsTr("Save all")
                                onClicked: tools.saveAll()
                                QQC2.ToolTip.visible: hovered
                                QQC2.ToolTip.text: qsTr("Save every file to Downloads")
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
                            RowLayout {
                                Kirigami.SelectableLabel { Layout.fillWidth: true; text: root.summary; textFormat: Text.PlainText; wrapMode: Text.Wrap }
                                QQC2.ToolButton { Layout.alignment: Qt.AlignTop; icon.name: "dialog-close"; display: QQC2.AbstractButton.IconOnly; text: qsTr("Close the summary"); onClicked: root.summary = ""; QQC2.ToolTip.visible: hovered; QQC2.ToolTip.text: text }
                            }
                            QQC2.Label { Layout.fillWidth: true; wrapMode: Text.Wrap; text: qsTr("Written on this PC by %1. It can be wrong.").arg(root.helper); font: Kirigami.Theme.smallFont; opacity: 0.7 }
                        }
                    }
                    component Bar: Kirigami.InlineMessage {
                        Layout.fillWidth: true
                        Layout.leftMargin: Kirigami.Units.gridUnit
                        Layout.rightMargin: Kirigami.Units.gridUnit
                        Layout.bottomMargin: visible ? Kirigami.Units.largeSpacing : 0
                    }
                    Bar {
                        objectName: "cautionBar"
                        visible: root.cautions.length > 0
                        type: root.mail?.warnings?.some(w => w.kind !== "reply") ? Kirigami.MessageType.Warning : Kirigami.MessageType.Information
                        text: root.cautions.join("\n")
                    }
                    Bar {
                        visible: !!root.mail?.unfinished
                        text: qsTr("This message isn't finished.")
                        actions: Kirigami.Action { icon.name: "document-edit"; text: qsTr("Continue writing"); onTriggered: root.command("edit", root.mail.id) }
                    }
                    InviteCard {
                        id: invitation
                        Layout.fillWidth: true
                        Layout.leftMargin: Kirigami.Units.gridUnit
                        Layout.rightMargin: Kirigami.Units.gridUnit
                        Layout.bottomMargin: Kirigami.Units.largeSpacing
                        mail: root.mail
                        onSay: text => root.say(text)
                        onAnswered: (draft, due, undo) => root.command("answered", {due: due, undo: undo})
                    }
                    // Beside each other when they fit; otherwise the buttons go below.
                    GridLayout {
                        Layout.fillWidth: true
                        Layout.leftMargin: Kirigami.Units.gridUnit
                        Layout.rightMargin: Kirigami.Units.gridUnit
                        Layout.bottomMargin: Kirigami.Units.largeSpacing
                        visible: root.hasRemote && !root.imagesShown
                        columns: width - showOnce.implicitWidth - (showAlways.visible ? showAlways.implicitWidth : 0) > Kirigami.Units.gridUnit * 14 ? 2 : 1
                        rowSpacing: Kirigami.Units.smallSpacing
                        QQC2.Label {
                            Layout.fillWidth: true
                            text: qsTr("Online images are blocked, so the sender can't see that you opened this.")
                            wrapMode: Text.Wrap
                            opacity: 0.7
                        }
                        Flow {
                            Layout.fillWidth: parent.columns === 1
                            Layout.preferredWidth: showOnce.implicitWidth + (showAlways.visible ? showAlways.implicitWidth + spacing : 0)
                            spacing: Kirigami.Units.smallSpacing
                            QQC2.Button { id: showOnce; objectName: "showImages"; text: qsTr("Show images"); onClicked: root.showImages() }
                            QQC2.Button {
                                id: showAlways
                                objectName: "alwaysImages"
                                visible: !root.forged && root.sender !== ""
                                text: qsTr("Always from this sender")
                                onClicked: root.alwaysImages()
                                QQC2.ToolTip.visible: hovered
                                QQC2.ToolTip.text: qsTr("Always show images from %1").arg(root.sender)
                            }
                        }
                    }
                    Kirigami.Separator { Layout.fillWidth: true }
                }
            }
            // What was just done with a file. It lies over the top, so the text doesn't jump.
            Rectangle {
                anchors { left: parent.left; right: parent.right; top: parent.top; margins: Kirigami.Units.smallSpacing }
                visible: root.notice !== ""
                height: told.implicitHeight
                radius: Kirigami.Units.cornerRadius
                color: Kirigami.Theme.backgroundColor
                Kirigami.InlineMessage {
                    id: told
                    objectName: "notice"
                    width: parent.width
                    visible: parent.visible
                    text: root.notice
                    actions: [
                        Kirigami.Action {
                            visible: root.savedPath !== ""
                            icon.name: "folder-open"
                            text: qsTr("Show in folder")
                            onTriggered: Mail.showInFolder(root.savedPath)
                        },
                        Kirigami.Action { icon.name: "dialog-close"; text: qsTr("Close"); displayHint: Kirigami.DisplayHint.IconOnly; onTriggered: root.notice = "" }
                    ]
                }
                HoverHandler { id: reading }
                Timer { interval: 12000; running: root.notice !== "" && !root.notice.endsWith("…") && !reading.hovered; onTriggered: root.notice = "" }
            }
        }
    }
    // Where a link goes, before it is clicked.
    Rectangle {
        objectName: "linkStrip"
        readonly property var odd: (root.mail?.falseLinks ?? []).find(l => Mail.sameLink(l.url, root.hovered)) ?? null
        anchors { left: parent.left; bottom: parent.bottom }
        visible: root.hovered !== ""
        width: Math.min(goes.implicitWidth + Kirigami.Units.largeSpacing * 2, root.width)
        height: goes.implicitHeight + Kirigami.Units.smallSpacing * 2
        color: Kirigami.Theme.backgroundColor
        border.color: odd ? Kirigami.Theme.negativeTextColor : Kirigami.ColorUtils.linearInterpolation(Kirigami.Theme.backgroundColor, Kirigami.Theme.textColor, 0.3)
        QQC2.Label {
            id: goes
            anchors { fill: parent; leftMargin: Kirigami.Units.largeSpacing; rightMargin: Kirigami.Units.largeSpacing }
            verticalAlignment: Text.AlignVCenter
            textFormat: parent.odd ? Text.PlainText : Text.StyledText
            elide: Text.ElideRight
            color: parent.odd ? Kirigami.Theme.negativeTextColor : Kirigami.Theme.textColor
            text: parent.odd ? qsTr("Opens %1, not %2").arg(parent.odd.opens).arg(parent.odd.shows) : root.plainly(root.hovered)
        }
    }
    MailTools {
        id: tools
        anchors { fill: parent; topMargin: toolRow.y + toolRow.height + Kirigami.Units.smallSpacing }
        mail: root.mail
        status: root.notice
        images: root.imagesShown
        onSay: text => root.say(text)
        onNotice: text => { if (!text || text.endsWith("…")) root.savedPath = ""; root.notice = text }
        onSaved: path => { root.savedPath = path; root.notice = qsTr("Saved to %1").arg(path) }
    }
    QQC2.Menu {
        id: fileMenu
        objectName: "fileMenu"
        onClosed: tools.takeKeys() // a closing menu gives the keyboard back to what had it before
        property var file: null
        function show(f, item, at) { file = f; popup(item, at.x, at.y) }
        QQC2.MenuItem { icon.name: "document-open"; text: qsTr("Open"); onTriggered: tools.open(fileMenu.file) }
        QQC2.MenuItem { visible: !!fileMenu.file && tools.canPreview(fileMenu.file); height: visible ? implicitHeight : 0; icon.name: "view-preview"; text: qsTr("Preview"); onTriggered: tools.preview(fileMenu.file) }
        QQC2.MenuItem { icon.name: "document-save"; text: qsTr("Save to Downloads"); onTriggered: tools.save(fileMenu.file) }
        QQC2.MenuItem { icon.name: "document-save-as"; text: qsTr("Save as…"); onTriggered: tools.saveAs(fileMenu.file) }
    }
    // The web view takes a moment to start, so it is warmed up once the window is on screen.
    Timer { interval: 700; running: true; onTriggered: web.active = true }
}
