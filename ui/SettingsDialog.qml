import QtQuick
import QtQuick.Controls as QQC2
import QtQuick.Dialogs
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

// Every change is saved as it is made, so there is no Save button.
QQC2.Dialog {
    id: root
    objectName: "settings"
    property var host
    property var templates: []
    property var removed: null // the last template taken out, for Undo
    property int typed: 0      // counts edits, so the notes under each template keep up
    property var models: null  // null while asking, "off" when Ollama didn't answer
    property double accountId: -1
    readonly property var chosen: Mail.accounts.find(a => a.id === accountId) ?? null
    readonly property var s: Mail.settings
    readonly property var pages: [
        {id: "mail", name: qsTr("Mail"), icon: "mail-read"},
        {id: "notifications", name: qsTr("Notifications"), icon: "notifications"},
        {id: "rules", name: qsTr("Rules"), icon: "view-filter"},
        {id: "accounts", name: qsTr("Accounts"), icon: "user-identity"},
        {id: "writing", name: qsTr("Writing"), icon: "document-edit"},
        {id: "folders", name: qsTr("Folders"), icon: "folder"},
        {id: "shortcuts", name: qsTr("Shortcuts"), icon: "configure-shortcuts"},
        {id: "about", name: qsTr("About"), icon: "help-about"}
    ]

    function show(page, id) {
        templates = JSON.parse(JSON.stringify(s.templates ?? []))
        removed = null
        askModels()
        ruleList.start()
        told = ""
        if (page) menu.currentIndex = pages.findIndex(p => p.id === page)
        pickAccount(Mail.accounts.find(a => a.id === id)?.id ?? Mail.accounts[0]?.id ?? -1)
        open()
        menu.forceActiveFocus(Qt.TabFocusReason)
    }
    // How much mail of the chosen account is on this PC.
    property var store: null
    property bool counting: false
    function count() {
        if (counting || !chosen) return
        const id = accountId
        counting = true
        Mail.call("storage", {account: id}, (r, e) => { counting = false; if (!e && id === accountId) store = r; else if (id !== accountId) count() })
    }
    function keep(choice) { Mail.call("keep", Object.assign({account: accountId}, choice), () => { Mail.loadSettings(); count() }) }
    function storeText() {
        if (!store) return qsTr("Counting…")
        const n = v => Number(v).toLocaleString(Qt.locale(), "f", 0)
        const parts = [qsTr("Uses about %1. %2 of %3 messages have their text on this PC.").arg(Qt.locale().formattedDataSize(store.textBytes + store.fileBytes, 1, Locale.DataSizeTraditionalFormat)).arg(n(store.withText)).arg(n(store.messages))]
        if (store.left > 0) parts.push(store.tomorrow ? qsTr("%1 still to download. Google limits downloads per day, so they continue tomorrow.").arg(n(store.left))
                                     : chosen?.state === "live" ? qsTr("Downloading %1 more.").arg(n(store.left)) : qsTr("%1 more download once this account is connected.").arg(n(store.left)))
        return parts.join(" ")
    }
    function askModels() {
        models = null
        Mail.call("ai_models", {}, (list, e) => {
            models = e ? "off" : list
            model.currentIndex = e ? 0 : Math.max(0, list.indexOf(s.aiModel ?? "") + 1)
        })
    }
    function setQuiet(values) { set("quietHours", Object.assign({}, s.quietHours ?? {}, values)) }
    function set(key, value) { Mail.saveSettings({[key]: value}) }
    function pickAccount(id) {
        flush()
        accountId = id
        store = null
        count()
        person.text = chosen?.name ?? ""
        signature.text = s.signatures?.[id] ?? ""
        signature.dirty = false
        aliases = JSON.parse(JSON.stringify(s.aliases?.[id] ?? []))
        told = ""
    }
    // ---- other addresses of the chosen account
    property var aliases: []
    function saveAliases() {
        const good = aliases.map(a => ({name: a.name.trim(), addr: a.addr.trim()})).filter(a => /^[^\s<>,;"]+@[^\s<>,;"]+\.[^\s<>,;"]+$/.test(a.addr))
        if (chosen && JSON.stringify(good) !== JSON.stringify(s.aliases?.[accountId] ?? [])) set("aliases", Object.assign({}, s.aliases ?? {}, {[accountId]: good}))
    }
    function removeAlias(i) { aliases = aliases.filter((a, n) => n !== i); saveAliases() }
    // ---- contacts from elsewhere
    property string told: ""
    property bool fetching: false
    function brought(r, e) { fetching = false; told = e || (r.new === 1 ? qsTr("1 new contact added.") : qsTr("%1 new contacts added.").arg(r.new)) }
    function outlookContacts() {
        const id = accountId
        fetching = true
        told = qsTr("Asking Microsoft…")
        Mail.call("outlook_contacts", {account: id}, (r, e) => {
            if (e || !r.url) { brought(r, e); return }
            told = qsTr("Allow it in your browser, then come back here.")
            Mail.openLink(r.url)
            Mail.call("outlook_contacts", {account: id, finish: true}, brought)
        })
    }
    FileDialog {
        id: contactFile
        nameFilters: [qsTr("Contacts (*.vcf *.vcard)"), qsTr("All files (*)")]
        onAccepted: { root.fetching = true; Mail.call("import_contacts", {path: Mail.localPath(selectedFile)}, root.brought) }
    }
    // Text is saved when you leave the box, switch account or close the window.
    function flush() {
        if (signature.dirty && chosen) { signature.dirty = false; set("signatures", Object.assign({}, s.signatures ?? {}, {[accountId]: signature.text})) }
        if (visible && chosen && person.text.trim() && person.text.trim() !== (chosen.name ?? "")) Mail.call("rename_account", {account: accountId, name: person.text})
    }
    // An unfinished template is kept too; it just can't be used yet.
    function saveTemplates() {
        const all = templates.filter(t => t.name || t.text)
        if (JSON.stringify(all) !== JSON.stringify(s.templates ?? [])) set("templates", all)
    }
    // Not in the button itself, because changing the list destroys the row it's in.
    function removeTemplate(i) {
        const all = templates
        removed = {at: i, was: all[i]}
        templates = all.filter((t, n) => n !== i)
        saveTemplates()
    }
    function templateNote(i) {
        typed // look again after each edit
        const t = templates[i]
        if (!t || !t.name && !t.text) return ""
        if (!t.name) return qsTr("Give it a name to use it.")
        if (!t.text) return qsTr("Add the text it should insert.")
        const first = templates.findIndex(o => o.name.toLowerCase() === t.name.toLowerCase())
        return first < i ? qsTr("Another template is already called %1, so typing ;%1 inserts that one.").arg(t.name) : ""
    }
    onAboutToHide: { flush(); saveTemplates(); saveAliases(); ruleList.save() }
    // Accounts can come and go while this is open.
    Connections {
        target: Mail
        function onStateChanged() {
            if (!root.visible) return
            const ids = Mail.accounts.map(a => a.id), added = ids.find(id => !root.known.includes(id))
            if (added !== undefined && root.known.length < ids.length) root.pickAccount(added)
            else if (!root.chosen) root.pickAccount(ids[0] ?? -1)
            root.known = ids
        }
    }
    property var known: []
    onAboutToShow: known = Mail.accounts.map(a => a.id)

    parent: QQC2.Overlay.overlay
    anchors.centerIn: parent
    width: Math.min(parent.width - 40, 780)
    height: Math.min(parent.height - 40, 600)
    modal: true
    padding: 0
    title: qsTr("Settings")

    // A named choice with its explanation, and the control on the right.
    component Choice: RowLayout {
        property alias title: heading.text
        property alias note: detail.text
        Layout.fillWidth: true
        spacing: Kirigami.Units.gridUnit
        ColumnLayout {
            Layout.fillWidth: true
            spacing: 0
            QQC2.Label { id: heading; Layout.fillWidth: true; wrapMode: Text.Wrap }
            QQC2.Label { id: detail; Layout.fillWidth: true; visible: text !== ""; wrapMode: Text.Wrap; opacity: 0.7; font: Kirigami.Theme.smallFont }
        }
    }
    component Quiet: QQC2.Label { Layout.fillWidth: true; wrapMode: Text.Wrap; opacity: 0.75 }
    component Title: Kirigami.Heading { level: 4; Layout.fillWidth: true; Layout.topMargin: Kirigami.Units.largeSpacing; elide: Text.ElideMiddle }
    component Toggle: QQC2.Switch {
        property string key
        property bool standard: false
        checked: root.s[key] ?? standard
        onToggled: { root.set(key, checked); checked = Qt.binding(() => root.s[key] ?? standard) }
    }
    component KeyRow: RowLayout {
        required property var modelData
        Layout.fillWidth: true
        QQC2.Label { Layout.fillWidth: true; text: modelData.name }
        QQC2.Label { text: modelData.keys.join(qsTr(" or ")); opacity: 0.7 }
    }
    component Pick: QQC2.ComboBox {
        property string key
        property string label
        Accessible.name: label + ", " + displayText
        property var values: []
        property var standard
        currentIndex: Math.max(0, values.indexOf(root.s[key] ?? standard))
        onActivated: i => { root.set(key, values[i]); currentIndex = Qt.binding(() => Math.max(0, values.indexOf(root.s[key] ?? standard))) }
    }
    component Page: QQC2.ScrollView {
        id: page
        default property alias content: column.data
        contentWidth: availableWidth
        ColumnLayout {
            id: column
            x: Kirigami.Units.gridUnit
            y: Kirigami.Units.gridUnit
            width: page.availableWidth - 2 * Kirigami.Units.gridUnit
            spacing: Kirigami.Units.gridUnit
        }
        contentHeight: column.implicitHeight + 2 * Kirigami.Units.gridUnit
    }

    contentItem: RowLayout {
        spacing: 0
        ListView {
            id: menu
            objectName: "settingsPages"
            Layout.preferredWidth: Kirigami.Units.gridUnit * 10
            Layout.fillHeight: true
            Layout.topMargin: Kirigami.Units.smallSpacing
            clip: true
            keyNavigationEnabled: true
            activeFocusOnTab: true
            Accessible.name: qsTr("Settings pages")
            boundsBehavior: Flickable.StopAtBounds
            highlightMoveDuration: 0
            currentIndex: 0
            model: root.pages
            delegate: QQC2.ItemDelegate {
                required property var modelData
                required property int index
                width: ListView.view.width
                icon.name: modelData.icon
                text: modelData.name
                highlighted: ListView.isCurrentItem
                onClicked: { menu.currentIndex = index; menu.forceActiveFocus(Qt.MouseFocusReason) }
                Rectangle {
                    anchors { fill: parent; margins: 2 }
                    visible: parent.highlighted && menu.activeFocus
                    color: "transparent"
                    radius: Kirigami.Units.cornerRadius / 2
                    border { width: 2; color: Kirigami.Theme.textColor }
                }
            }
        }
        Kirigami.Separator { Layout.fillHeight: true }
        StackLayout {
            Layout.fillWidth: true
            Layout.fillHeight: true
            currentIndex: menu.currentIndex

            Page {
                Choice {
                    title: qsTr("Mark mail as read")
                    Pick { label: qsTr("Mark mail as read"); key: "markReadAfter"; standard: 0; values: [0, 2, 5, -1]; model: [qsTr("When I open it"), qsTr("After 2 seconds"), qsTr("After 5 seconds"), qsTr("Only when I say so")] }
                }
                Choice {
                    title: qsTr("Message list")
                    note: qsTr("Compact leaves out the first line of text, so more mail fits.")
                    Pick { label: qsTr("Message list"); key: "compact"; standard: false; values: [false, true]; model: [qsTr("Comfortable"), qsTr("Compact")] }
                }
                Choice {
                    title: qsTr("Text size in messages")
                    Pick { label: qsTr("Text size in messages"); key: "textSize"; standard: 100; values: [90, 100, 115, 130, 150]; model: ["90%", "100%", "115%", "130%", "150%"] }
                }
                Choice {
                    title: qsTr("Always show online images")
                    note: qsTr("Senders can then see when and where you open their mail.")
                    Toggle { key: "alwaysImages"; Accessible.name: qsTr("Always show online images") }
                }
                ColumnLayout {
                    Layout.fillWidth: true
                    visible: (root.s.imagesFrom ?? []).length > 0 && !root.s.alwaysImages
                    QQC2.Label { text: qsTr("Always show images from") }
                    PeopleList { key: "imagesFrom" }
                }
                Choice {
                    title: qsTr("Language")
                    QQC2.ComboBox {
                        objectName: "languagePick"
                        readonly property var all: Mail.languages()
                        readonly property int now: all.findIndex(l => l.id === root.s.language) + 1
                        Accessible.name: qsTr("Language") + ", " + displayText
                        model: [qsTr("Same as the desktop")].concat(all.map(l => l.name))
                        currentIndex: now
                        onActivated: i => { Mail.setLanguage(i > 0 ? all[i - 1].id : ""); currentIndex = Qt.binding(() => now) }
                    }
                }
                Choice {
                    title: qsTr("Time to change your mind")
                    note: qsTr("How long sending, archiving and deleting can be undone.")
                    QQC2.SpinBox {
                        objectName: "undoTime"
                        from: 0; to: 60
                        value: root.s.undoSeconds ?? 8
                        Accessible.name: qsTr("Time to change your mind, in seconds")
                        implicitWidth: Kirigami.Units.gridUnit * 8
                        textFromValue: v => v === 1 ? qsTr("1 second") : qsTr("%1 seconds").arg(v)
                        valueFromText: t => parseInt(t) || 0
                        validator: RegularExpressionValidator { regularExpression: /\d{1,2}\D*/ }
                        onValueModified: root.set("undoSeconds", value)
                        Rectangle {
                            anchors.fill: parent
                            visible: !parent.activeFocus
                            color: "transparent"
                            radius: Kirigami.Units.cornerRadius / 2
                            border.color: Kirigami.ColorUtils.linearInterpolation(Kirigami.Theme.backgroundColor, Kirigami.Theme.textColor, 0.5)
                        }
                    }
                }
            }
            Page {
                Choice {
                    title: qsTr("Notify me about new mail")
                    note: qsTr("You still hear about mail that couldn't be sent, reminders and snoozed mail.")
                    Toggle { id: notify; key: "notify"; standard: true; Accessible.name: qsTr("Notify me about new mail") }
                }
                Choice {
                    title: qsTr("Only mail from people")
                    note: qsTr("Newsletters and automatic mail arrive quietly.")
                    Toggle { key: "notifyPeopleOnly"; enabled: notify.checked; Accessible.name: qsTr("Only mail from people") }
                }
                Choice {
                    title: qsTr("Only from people I choose")
                    Toggle { id: chosenOnly; key: "notifyChosenOnly"; enabled: notify.checked; Accessible.name: qsTr("Only from people I choose") }
                }
                PeopleList {
                    visible: chosenOnly.checked && notify.checked
                    key: "notifyFrom"
                    empty: qsTr("Nobody is chosen yet, so new mail stays quiet.")
                    adding: qsTr("Address, or @example.com for everyone there")
                }
                Choice {
                    title: qsTr("Quiet hours")
                    note: qsTr("Mail still arrives, but nothing pops up.")
                    QQC2.Switch {
                        id: quietOn
                        objectName: "quietHours"
                        Accessible.name: qsTr("Quiet hours")
                        checked: root.s.quietHours?.on ?? false
                        onToggled: { root.setQuiet({on: checked}); checked = Qt.binding(() => root.s.quietHours?.on ?? false) }
                    }
                }
                RowLayout {
                    visible: quietOn.checked
                    component Hour: QQC2.ComboBox {
                        property string part
                        property int standard
                        property string label
                        readonly property int now: Math.round((root.s.quietHours?.[part] ?? standard) / 30)
                        Accessible.name: label + ", " + displayText
                        model: Array.from({length: 48}, (x, i) => new Date(2000, 0, 1, Math.floor(i / 2), i % 2 * 30).toLocaleTimeString(Qt.locale(), Locale.ShortFormat))
                        currentIndex: now
                        onActivated: i => { root.setQuiet({[part]: i * 30}); currentIndex = Qt.binding(() => now) }
                    }
                    QQC2.Label { text: qsTr("From") }
                    Hour { part: "from"; standard: 1320; label: qsTr("Quiet from") }
                    QQC2.Label { text: qsTr("to") }
                    Hour { part: "to"; standard: 420; label: qsTr("Quiet until") }
                }
                Choice {
                    title: qsTr("Icon in the system tray")
                    note: qsTr("Shows how many unread messages there are, also when this window is closed.")
                    Toggle { key: "tray"; standard: true; Accessible.name: qsTr("Icon in the system tray") }
                }
                Choice {
                    title: qsTr("Show sender and subject")
                    note: qsTr("Turn this off to keep them private when others can see your screen.")
                    Toggle { key: "notifyPreview"; standard: true; enabled: notify.checked; Accessible.name: qsTr("Show sender and subject") }
                }
                Kirigami.Separator { Layout.fillWidth: true; visible: Mail.accounts.length > 0 }
                Repeater {
                    model: Mail.accounts
                    Choice {
                        id: accountChoice
                        required property var modelData
                        readonly property var muted: root.s.mutedAccounts ?? []
                        title: modelData.email
                        QQC2.Switch {
                            enabled: notify.checked
                            Accessible.name: qsTr("Notify for %1").arg(accountChoice.modelData.email)
                            checked: !accountChoice.muted.includes(accountChoice.modelData.id)
                            onToggled: {
                                const rest = accountChoice.muted.filter(id => id !== accountChoice.modelData.id)
                                root.set("mutedAccounts", checked ? rest : rest.concat([accountChoice.modelData.id]))
                                checked = Qt.binding(() => !accountChoice.muted.includes(accountChoice.modelData.id))
                            }
                        }
                    }
                }
            }
            Page {
                RuleList { id: ruleList; Layout.fillWidth: true }
                Title { text: qsTr("Blocked senders") }
                PeopleList { key: "blocked"; empty: qsTr("Nobody is blocked. Mail from people you block goes straight to Spam."); adding: qsTr("Address, or @example.com for everyone there") }
            }
            Page {
                RowLayout {
                    Layout.fillWidth: true
                    QQC2.ComboBox {
                        Layout.fillWidth: true
                        visible: Mail.accounts.length > 0
                        model: Mail.accounts.map(a => a.state === "reconnect" ? qsTr("%1 (needs you to sign in)").arg(a.email) : a.email)
                        currentIndex: Mail.accounts.findIndex(a => a.id === root.accountId)
                        Accessible.name: qsTr("Account") + ", " + displayText
                        onActivated: i => { root.pickAccount(Mail.accounts[i].id); currentIndex = Qt.binding(() => Mail.accounts.findIndex(a => a.id === root.accountId)) }
                    }
                    QQC2.Button { icon.name: "list-add"; text: qsTr("Add account"); onClicked: root.host.addAccount() }
                }
                Quiet { visible: Mail.accounts.length === 0; text: qsTr("Add an account to start getting mail.") }
                Kirigami.InlineMessage {
                    objectName: "accountState"
                    readonly property string state_: root.chosen?.state ?? "live"
                    Layout.fillWidth: true
                    visible: !!root.chosen && state_ !== "live"
                    type: state_ === "reconnect" ? Kirigami.MessageType.Warning : Kirigami.MessageType.Information
                    text: root.chosen?.detail || qsTr("Connecting")
                    actions: Kirigami.Action {
                        visible: ["reconnect", "offline"].includes(root.chosen?.state)
                        text: root.chosen?.state === "reconnect" ? qsTr("Sign in again") : qsTr("Try now")
                        onTriggered: root.chosen.state === "reconnect" ? root.host.signInAgain(root.chosen.email) : Mail.retry()
                    }
                }
                Quiet { visible: root.chosen?.state === "live"; text: qsTr("Connected. New mail arrives as it's sent.") }
                ColumnLayout {
                    Layout.fillWidth: true
                    visible: !!root.chosen
                    QQC2.Label { text: person.label }
                    TextBox { id: person; objectName: "person"; label: qsTr("Your name, as others see it"); Layout.fillWidth: true; onEditingFinished: root.flush() }
                    QQC2.Label { Layout.topMargin: Kirigami.Units.largeSpacing; text: signature.label }
                    TextPad {
                        id: signature
                        objectName: "signature"
                        label: qsTr("Signature")
                        property bool dirty: false
                        Layout.fillWidth: true
                        Layout.minimumHeight: Kirigami.Units.gridUnit * 5
                        onTextChanged: if (activeFocus) dirty = true
                        onActiveFocusChanged: if (!activeFocus) root.flush()
                    }
                }
                ColumnLayout {
                    Layout.fillWidth: true
                    visible: !!root.chosen
                    QQC2.Label { text: qsTr("Other addresses you can send from") }
                    Quiet { font: Kirigami.Theme.smallFont; text: qsTr("For addresses your mail service already lets you use. They appear under From while writing.") }
                    Repeater {
                        model: root.aliases
                        RowLayout {
                            id: alias
                            required property var modelData
                            required property int index
                            Layout.fillWidth: true
                            TextBox { objectName: "aliasAddr"; label: qsTr("Address"); placeholderText: label; Layout.fillWidth: true; text: alias.modelData.addr; onTextEdited: root.aliases[alias.index].addr = text; onEditingFinished: root.saveAliases() }
                            TextBox { label: qsTr("Name, if different"); placeholderText: label; Layout.fillWidth: true; text: alias.modelData.name; onTextEdited: root.aliases[alias.index].name = text; onEditingFinished: root.saveAliases() }
                            QQC2.ToolButton { icon.name: "edit-delete"; display: QQC2.AbstractButton.IconOnly; text: qsTr("Remove address"); onClicked: root.removeAlias(alias.index); QQC2.ToolTip.visible: hovered; QQC2.ToolTip.text: text }
                        }
                    }
                    QQC2.Button { objectName: "addAlias"; icon.name: "list-add"; text: qsTr("Add address"); onClicked: root.aliases = root.aliases.concat([{name: "", addr: ""}]) }
                }
                Choice {
                    visible: !!root.chosen
                    title: qsTr("Keep on this PC")
                    note: qsTr("Older mail stays listed and opens when you're online, but search only finds its sender and subject. Nothing is deleted from your account.")
                    QQC2.ComboBox {
                        objectName: "keepChoice"
                        readonly property var values: ["3months", "year", "newest", "all"]
                        readonly property int now: Math.max(0, values.indexOf(root.s.keep?.[root.accountId] ?? "newest"))
                        Layout.preferredWidth: Kirigami.Units.gridUnit * 14
                        Accessible.name: qsTr("Keep on this PC") + ", " + displayText
                        model: [qsTr("Last 3 months"), qsTr("Last year"), qsTr("Newest 5,000 per folder"), qsTr("Everything")]
                        currentIndex: now
                        onActivated: i => { root.keep({keep: values[i]}); currentIndex = Qt.binding(() => now) }
                    }
                }
                Choice {
                    visible: !!root.chosen
                    title: qsTr("Keep attachments too")
                    note: qsTr("They open without a connection, but take much more space.")
                    QQC2.Switch {
                        objectName: "keepFiles"
                        readonly property bool now: root.s.keepFiles?.[root.accountId] ?? false
                        Accessible.name: qsTr("Keep attachments too")
                        checked: now
                        onToggled: { root.keep({files: checked}); checked = Qt.binding(() => now) }
                    }
                }
                Quiet {
                    objectName: "storeText"
                    visible: !!root.chosen
                    text: root.storeText()
                    Timer { interval: 3000; repeat: true; running: root.visible && parent.visible; onTriggered: root.count() }
                }
                Flow {
                    Layout.fillWidth: true
                    spacing: Kirigami.Units.smallSpacing
                    QQC2.Button { visible: root.chosen?.kind === "outlook"; enabled: !root.fetching; icon.name: "view-pim-contacts"; text: qsTr("Get my Outlook contacts"); onClicked: root.outlookContacts() }
                    QQC2.Button { enabled: !root.fetching; icon.name: "document-import"; text: qsTr("Import contacts from a file…"); onClicked: contactFile.open() }
                }
                Quiet { visible: text !== ""; text: root.told }
                RowLayout {
                    visible: !!root.chosen
                    QQC2.Button { icon.name: "unlock"; text: qsTr("Sign in again"); onClicked: root.host.signInAgain(root.chosen.email) }
                    QQC2.Button { icon.name: "edit-delete"; text: qsTr("Remove from this PC…"); onClicked: root.host.askRemoval(root.chosen) }
                }
            }
            Page {
                Choice {
                    title: qsTr("Send new messages from")
                    note: qsTr("Replies always use the account that got the mail.")
                    visible: Mail.accounts.length > 1
                    Pick { label: qsTr("Send new messages from"); key: "defaultAccount"; values: Mail.accounts.map(a => a.id); model: Mail.accounts.map(a => a.email) }
                }
                Choice {
                    title: qsTr("Keep drafts on the mail server too")
                    note: qsTr("So you can finish a message on another device.")
                    Toggle { key: "syncDrafts"; standard: true; Accessible.name: qsTr("Keep drafts on the mail server too") }
                }
                Quiet { text: qsTr("Signatures are set for each account, under Accounts.") }

                Title { text: qsTr("Templates") }
                Quiet { text: qsTr("While writing, type ; and the template's name, then a space.") }
                Repeater {
                    model: root.templates
                    ColumnLayout {
                        id: entry
                        required property var modelData
                        required property int index
                        readonly property string note: root.templateNote(index)
                        Layout.fillWidth: true
                        RowLayout {
                            TextBox {
                                objectName: "templateName"
                                label: qsTr("Template name")
                                Layout.fillWidth: true
                                text: entry.modelData.name
                                placeholderText: qsTr("Name, one word")
                                // The name is typed after ; so it can't hold spaces.
                                onTextEdited: {
                                    const at = cursorPosition, clean = text.replace(/\s/g, "")
                                    if (clean !== text) { text = clean; cursorPosition = Math.min(at, clean.length) }
                                    root.templates[entry.index].name = clean
                                    root.typed++
                                }
                                onEditingFinished: root.saveTemplates()
                            }
                            QQC2.ToolButton {
                                objectName: "removeTemplate"
                                icon.name: "edit-delete"
                                text: qsTr("Remove")
                                display: QQC2.AbstractButton.IconOnly
                                Accessible.name: qsTr("Remove template %1").arg(entry.modelData.name)
                                QQC2.ToolTip.visible: hovered
                                QQC2.ToolTip.text: text
                                onClicked: root.removeTemplate(entry.index)
                            }
                        }
                        TextPad {
                            objectName: "templateText"
                            label: qsTr("Template text")
                            Layout.fillWidth: true
                            text: entry.modelData.text
                            placeholderText: qsTr("Text to insert")
                            onTextChanged: if (activeFocus) { root.templates[entry.index].text = text; root.typed++ }
                            onEditingFinished: root.saveTemplates()
                        }
                        Quiet { objectName: "templateNote"; visible: text !== ""; text: entry.note; font: Kirigami.Theme.smallFont }
                    }
                }
                RowLayout {
                    visible: !!root.removed
                    QQC2.Label { Layout.fillWidth: true; elide: Text.ElideRight; text: root.removed?.was.name ? qsTr("Removed %1.").arg(root.removed.was.name) : qsTr("Template removed.") }
                    QQC2.Button {
                        objectName: "undoRemove"
                        icon.name: "edit-undo"
                        text: qsTr("Undo")
                        onClicked: { const all = root.templates.slice(); all.splice(root.removed.at, 0, root.removed.was); root.removed = null; root.templates = all; root.saveTemplates() }
                    }
                }
                QQC2.Button { objectName: "addTemplate"; icon.name: "list-add"; text: qsTr("Add template"); onClicked: root.templates = root.templates.concat([{name: "", text: ""}]) }

                Title { text: qsTr("Local AI") }
                Quiet {
                    objectName: "aiState"
                    text: root.models === null ? qsTr("Looking for Ollama")
                        : root.models === "off" ? qsTr("Start Ollama to get summaries and reply drafts that never leave this PC.")
                        : root.models.length === 0 ? qsTr("Ollama is running but has no models yet. Download one with it, then check again.")
                        : qsTr("Summaries and reply drafts run on this PC through Ollama. Nothing is sent anywhere, and it only runs when you ask.")
                }
                QQC2.Button { visible: root.models === "off" || root.models?.length === 0; icon.name: "view-refresh"; text: qsTr("Check again"); onClicked: root.askModels() }
                Choice {
                    visible: Array.isArray(root.models) && root.models.length > 0
                    title: qsTr("Model")
                    note: root.s.aiModel && Array.isArray(root.models) && !root.models.includes(root.s.aiModel) ? qsTr("%1 isn't installed any more, so Lorikeet chooses one.").arg(root.s.aiModel) : ""
                    QQC2.ComboBox {
                        id: model
                        model: [qsTr("Choose automatically")].concat(Array.isArray(root.models) ? root.models : [])
                        Accessible.name: qsTr("Model") + ", " + displayText
                        onActivated: i => root.set("aiModel", i > 0 ? root.models[i - 1] : "")
                    }
                }
            }
            Page {
                Quiet { text: qsTr("Untick folders you don't want in the list. Their mail stays, and search still finds it. Right-click a folder in the list to rename, empty or delete it.") }
                Repeater {
                    model: Mail.accounts
                    ColumnLayout {
                        id: group
                        required property var modelData
                        Layout.fillWidth: true
                        spacing: 0
                        Title { visible: Mail.accounts.length > 1; Layout.topMargin: 0; Layout.bottomMargin: Kirigami.Units.smallSpacing; text: group.modelData.email }
                        Repeater {
                            model: Mail.folders.filter(f => f.role !== "inbox" && f.account === group.modelData.id)
                            QQC2.CheckBox {
                                required property var modelData
                                text: modelData.name
                                Accessible.name: Mail.accounts.length > 1 ? modelData.name + ", " + group.modelData.email : modelData.name
                                checked: !(root.s.hiddenFolders ?? []).includes(modelData.id)
                                onToggled: root.host.hideFolder(modelData, !checked)
                            }
                        }
                    }
                }
            }
            Page {
                ColumnLayout {
                    spacing: Kirigami.Units.smallSpacing
                    Repeater {
                        model: root.host?.commands.filter(c => c.keys.length > 0) ?? []
                        KeyRow {}
                    }
                    Kirigami.Heading { level: 4; Layout.topMargin: Kirigami.Units.gridUnit; text: qsTr("While writing") }
                    Repeater { model: root.host?.writing ?? []; KeyRow {} }
                }
            }
            Page {
                RowLayout {
                    spacing: Kirigami.Units.gridUnit
                    Image { source: "qrc:/icon.svg"; sourceSize: Qt.size(72, 72) }
                    ColumnLayout {
                        Kirigami.Heading { text: Qt.application.displayName || "Lorikeet" }
                        QQC2.Label { text: qsTr("Version %1").arg(Mail.version()) }
                    }
                }
                Choice {
                    title: qsTr("Tell me about new versions")
                    note: qsTr("Asks GitHub once a day. Nothing about you or your mail is sent.")
                    Toggle { key: "updates"; standard: true; Accessible.name: qsTr("Tell me about new versions") }
                }
                RowLayout {
                    visible: !!Mail.update.version
                    QQC2.Label { Layout.fillWidth: true; text: qsTr("Lorikeet %1 is out.").arg(Mail.update.version ?? "") }
                    QQC2.Button { text: qsTr("See what's new"); onClicked: Mail.openLink(Mail.update.url) }
                }
                QQC2.Label { Layout.fillWidth: true; wrapMode: Text.Wrap; opacity: 0.7; text: qsTr("Your mail is kept on this PC. Passwords and sign-ins are kept in your KDE wallet.") }
            }
        }
    }
}
