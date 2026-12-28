import QtCore
import QtQuick
import QtQuick.Controls as QQC2
import QtQuick.Dialogs
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

QQC2.ApplicationWindow {
    id: window
    width: 1240
    height: 780
    minimumWidth: 820
    minimumHeight: 480
    visible: true
    title: folderTitle
    color: Kirigami.Theme.backgroundColor

    readonly property var accounts: Mail.accounts
    readonly property string folderTitle: {
        if (Mail.query !== "") return qsTr("Search: %1").arg(Mail.query)
        if (Mail.folder < 0) return qsTr("Inbox")
        const f = Mail.folders.find(f => f.id === Mail.folder)
        return f ? f.name : qsTr("Inbox")
    }
    // Accounts that aren't working, with the ones only the user can fix first.
    readonly property var problems: accounts.filter(a => a.state !== "live" && a.state !== "connecting")
                                            .sort((a, b) => (b.state === "reconnect") - (a.state === "reconnect"))
    readonly property var problem: problems[0]
    function problemText() {
        const names = list => list.map(a => a.email).join(", ")
        if (problems.length === 0) return ""
        if (problems.some(a => a.state === "waiting")) return qsTr("Waiting for your wallet to unlock.")
        const signIn = problems.filter(a => a.state === "reconnect"), away = problems.filter(a => a.state !== "reconnect")
        const out = []
        if (signIn.length > 0) out.push(signIn.length === 1 ? qsTr("%1 needs a new sign-in.").arg(names(signIn)) : qsTr("These need a new sign-in: %1.").arg(names(signIn)))
        if (away.length > 0) out.push(away.length === accounts.length && away.length > 1 ? qsTr("All accounts are offline and reconnecting by themselves.")
                                    : away.length === 1 ? qsTr("%1 is offline and reconnecting by itself.").arg(names(away))
                                    : qsTr("These are offline and reconnecting by themselves: %1.").arg(names(away)))
        out.push(qsTr("Saved mail still works."))
        return out.join(" ")
    }

    // ---- short account names, so mail from different accounts can be told apart
    readonly property var accountNames: {
        const known = {"gmail.com": "Gmail", "googlemail.com": "Gmail", "proton.me": "Proton", "protonmail.com": "Proton", "pm.me": "Proton",
                       "icloud.com": "iCloud", "me.com": "iCloud"}
        const name = a => {
            const domain = a.email.split("@").pop().toLowerCase()
            const brand = domain.match(/^(hotmail|outlook|live|yahoo)\./)
            return known[domain] ?? (brand ? brand[1].charAt(0).toUpperCase() + brand[1].slice(1) : domain)
        }
        const user = a => a.email.split("@")[0]
        const out = {}
        for (const a of accounts) {
            const same = accounts.filter(b => name(b) === name(a))
            out[a.id] = same.length === 1 ? name(a) : same.filter(b => user(b) === user(a)).length === 1 ? user(a) : a.email
        }
        return out
    }
    readonly property bool mixed: accounts.length > 1 && (Mail.folder < 0 || Mail.query !== "")

    // ---- size and columns, remembered between runs
    Settings {
        id: layout
        location: StandardPaths.writableLocation(StandardPaths.StateLocation) + "/window.ini"
        property int width: 1240
        property int height: 780
        property bool maximized: false
        property int folders: 210
        property int messages: 390
    }
    Timer {
        id: keepLayout
        interval: 400
        onTriggered: window.saveLayout()
    }
    function saveLayout() {
        if (visibility !== Window.Windowed && visibility !== Window.Maximized) return // closed or minimised
        layout.maximized = visibility === Window.Maximized
        if (!layout.maximized) { layout.width = width; layout.height = height }
        layout.folders = folderPane.width
        layout.messages = messagePane.width
    }
    onClosing: saveLayout()
    onWidthChanged: keepLayout.restart()
    onHeightChanged: keepLayout.restart()
    onVisibilityChanged: keepLayout.restart()

    // ---- choosing and acting on conversations
    property var picked: ({})
    readonly property int pickedCount: Object.keys(picked).length
    readonly property bool inOutbox: Mail.folder === -3 && Mail.query === ""
    readonly property var viewFolder: Mail.folders.find(f => f.id === Mail.folder)
    readonly property var view: Mail.query !== "" ? null : Mail.folder // null for a search

    // "moved" means the window chose this message, after the one before it was dealt with.
    function openAt(row, moved, clicked) {
        if (row < 0 || row >= list.count) return
        list.currentIndex = row
        const mail = Mail.messages.at(row)
        if (inOutbox) return
        reader.open(mail)
        readLater.stop()
        let wait = Mail.settings.markReadAfter ?? 0 // seconds; below 0 means only by hand
        if (moved && wait === 0) wait = 2
        if (mail.seen || wait < 0) return
        readLater.conv = mail.conv
        // Marking can take the message off the list, so that waits until a double click is over.
        const pause = Math.max(wait * 1000, clicked ? Application.styleHints.mouseDoubleClickInterval : 0)
        if (pause === 0) readLater.mark(); else { readLater.interval = pause; readLater.start() }
    }
    Timer {
        id: readLater
        property double conv: -1
        function mark() { Mail.call("act", {action: "read", convs: [conv], folder: Mail.folder}) }
        onTriggered: if (reader.conv === conv) mark()
    }
    function step(by) { openAt(Math.max(0, Math.min(list.count - 1, list.currentIndex + by))) }
    function pick(row) {
        const conv = Mail.messages.at(row).conv
        if (!conv) return
        const next = Object.assign({}, picked)
        if (next[conv]) delete next[conv]; else next[conv] = true
        picked = next
    }
    function pickTo(row) {
        const next = Object.assign({}, picked)
        const from = Math.max(0, list.currentIndex)
        for (let i = Math.min(from, row); i <= Math.max(from, row); ++i) next[Mail.messages.at(i).conv] = true
        picked = next
    }
    function selectAll() {
        const next = {}
        for (let i = 0; i < list.count; ++i) next[Mail.messages.at(i).conv] = true
        picked = next
        if (Mail.more()) toast.show(qsTr("Selected the %1 loaded so far. Scroll down to load more.").arg(list.count))
    }
    function unpick(convs) {
        if (!convs.some(c => picked[c])) return
        const next = Object.assign({}, picked)
        for (const c of convs) delete next[c]
        picked = next
    }
    function targets() {
        if (pickedCount > 0) return Object.keys(picked).map(Number)
        if (list.currentIndex >= 0) return [Mail.messages.at(list.currentIndex).conv]
        return reader.conv >= 0 ? [reader.conv] : []
    }
    // The open conversation may not be in the list, after a search or a change of folder.
    property var openRow: null
    function refreshOpen() {
        const row = Mail.messages.indexOf(reader.conv)
        openRow = row >= 0 ? Mail.messages.at(row) : null
    }
    function stateOf(conv) {
        const row = Mail.messages.indexOf(conv)
        if (row >= 0) return Mail.messages.at(row)
        return {seen: reader.parts.every(m => m.seen), flagged: reader.parts.some(m => m.flagged), pinned: reader.parts.some(m => m.pinned), muted: reader.parts.some(m => m.muted)}
    }
    function accountFor(conv) {
        const row = Mail.messages.indexOf(conv)
        return row >= 0 ? Mail.messages.at(row).account : reader.mail?.account
    }
    function count(convs, what) { return convs.length > 1 ? qsTr("%1 conversations %2").arg(convs.length).arg(what) : what.charAt(0).toUpperCase() + what.slice(1) }

    // Takes conversations off the list and moves on to the next one.
    function leave(convs) {
        const row = list.currentIndex
        const above = convs.filter(c => { const i = Mail.messages.indexOf(c); return i >= 0 && i < row }).length
        Mail.hide(convs)
        unpick(convs)
        if (convs.includes(reader.conv)) {
            if (list.count > 0 && row >= 0) openAt(Math.min(row - above, list.count - 1), true); else reader.clear()
        }
    }
    // "from" is the folder of a message in its own window, whatever the list shows now.
    function act(action, dest, convs, from) {
        convs = convs ?? targets()
        if (convs.length === 0) return
        if (inOutbox && from === undefined) {
            if (action === "trash") dropDrafts(convs)
            return
        }
        const words = {archive: qsTr("archived"), trash: qsTr("moved to Trash"), spam: qsTr("marked as spam"), inbox: qsTr("moved to Inbox"), move: qsTr("moved")}
        const moves = action in words
        const folder = from ?? view ?? -1
        if (moves) leave(convs); else unpick(convs)
        Mail.call("act", {action: action, convs: convs, folder: folder, dest: dest ?? null}, (r, error) => {
            if (error) { toast.show(error); Mail.reloadNow(); return }
            if (moves) toast.show(count(convs, words[action]), () => Mail.call("undo", {batch: r.batch}, (r, e) => { if (e) toast.show(e) }))
            else {
                if (convs.includes(reader.conv)) reader.fetchParts()
                for (const w of messageWindows) if (convs.includes(w.conv)) w.refresh()
            }
        })
    }
    function dropDrafts(convs) {
        const gone = []
        let left = convs.length
        for (const c of convs) Mail.call("delete_draft", {draftId: -c}, (r, e) => {
            if (e) toast.show(e); else gone.push(-c)
            if (--left === 0 && gone.length > 0)
                toast.show(gone.length === 1 ? qsTr("Draft deleted") : qsTr("%1 drafts deleted").arg(gone.length),
                           () => { for (const id of gone) Mail.call("restore_draft", {draftId: id}, (r, e) => { if (e) toast.show(e) }) })
        })
        unpick(convs)
    }
    function toggle(field, off, on, convs) {
        convs = convs ?? targets()
        if (convs.length > 0) act(convs.every(c => stateOf(c)[field]) ? off : on, null, convs)
    }
    function askUnsubscribe(from = reader, questions = folderMenu) {
        const mail = from.mail
        if (!mail?.canUnsubscribe) return
        questions.ask(qsTr("Unsubscribe from %1?").arg(mail.fromName || mail.fromAddr), qsTr("Lorikeet asks the sender to stop sending you this newsletter."),
                       qsTr("Unsubscribe"), () => from.unsubscribe(), "news-unsubscribe")
    }
    function say(text) { toast.show(text) }

    // ---- pinning, muting and blocking
    function pin(convs, on) {
        if (convs.length === 0 || inOutbox) return
        unpick(convs)
        Mail.call("pin", {convs: convs, on: on}, (r, e) => {
            if (e) { toast.show(e); return }
            // Its own place may be further down than what is refreshed.
            if (!on && Mail.query === "") Mail.startOver()
            toast.show(on ? count(convs, qsTr("pinned to the top")) : count(convs, qsTr("unpinned")), () => pin(convs, !on))
        })
    }
    // Later answers skip the inbox, and so does what is there now.
    function mute(convs, on, from) {
        if (convs.length === 0 || inOutbox && from === undefined) return
        const role = from !== undefined ? Mail.folders.find(f => f.id === from)?.role ?? (from === -1 ? "inbox" : "") : viewFolder?.role ?? (view === -1 ? "inbox" : "")
        const folder = from ?? view ?? -1
        const go = on && role === "inbox"
        if (go) leave(convs); else unpick(convs)
        Mail.call("mute", {convs: convs, on: on}, (r, e) => {
            if (e) { toast.show(e); Mail.reloadNow(); return }
            const back = () => Mail.call("mute", {convs: convs, on: !on})
            if (!go) { toast.show(on ? count(convs, qsTr("muted")) : count(convs, qsTr("no longer muted")), back); return }
            Mail.call("act", {action: "archive", convs: convs, folder: folder, dest: null}, (r, e) => {
                if (e) { toast.show(e); Mail.reloadNow(); return }
                toast.show(count(convs, qsTr("muted and archived")), () => { back(); Mail.call("undo", {batch: r.batch}) })
            })
        })
    }
    function askBlock(mail, questions = folderMenu) {
        if (!mail?.fromAddr) return
        questions.ask(qsTr("Block %1?").arg(mail.fromAddr), qsTr("Mail from this address in your inbox moves to Spam, and new mail from it goes there too. Settings can unblock it."),
                      qsTr("Block"), () => block(mail.fromAddr), "im-ban-user")
    }
    function block(addr) {
        Mail.call("block", {addr: addr, on: true}, (r, e) => {
            if (e) { toast.show(e); return }
            if (r.convs) leave(r.convs)
            toast.show(qsTr("%1 is blocked").arg(addr), () => { Mail.call("block", {addr: addr, on: false}); if (r.batch) Mail.call("undo", {batch: r.batch}) })
        })
    }
    // ---- saved searches
    readonly property var searches: Mail.settings.searches ?? []
    function openSearch(query) { search.text = query; Mail.search(query) }
    function saveSearch(name, query) { Mail.saveSettings({searches: searches.filter(s => s.query !== query).concat([{name: name, query: query}])}) }
    function removeSearch(query) {
        const was = searches
        Mail.saveSettings({searches: was.filter(s => s.query !== query)})
        toast.show(qsTr("Saved search removed"), () => Mail.saveSettings({searches: was}))
    }
    readonly property bool searchSaved: searches.some(s => s.query === Mail.query)
    function answered(what) { toast.show(qsTr("Your answer is on its way"), what.undo) }
    function editDraft(message) { Mail.call("edit_draft", {message: message}, (r, e) => { if (e) toast.show(e); else reopen(r.draftId) }) }
    function importMail(folder) { importer.folder = folder; importer.open() }
    FileDialog {
        id: importer
        property var folder: null
        fileMode: FileDialog.OpenFiles
        nameFilters: [qsTr("Email files (*.eml)"), qsTr("All files (*)")]
        onAccepted: {
            toast.show(qsTr("Importing…"))
            Mail.call("import", {account: folder.account, folder: folder.id, paths: selectedFiles.map(f => Mail.localPath(f))},
                      (r, e) => toast.show(e || (r.count === 1 ? qsTr("1 message imported") : qsTr("%1 messages imported").arg(r.count))))
        }
    }
    // ---- dragging messages onto a folder
    property var carried: [] // conversations under the pointer
    property var carriedFrom: null // their account, or null when they are from several
    property point carriedAt
    readonly property var dropFolder: carried.length > 0 ? folderList.folderUnder(carriedAt) : null
    function canTake(f) {
        return !!f && f.id > 0 && f.account === carriedFrom && f.id !== Mail.folder && !["starred", "important", "all", "drafts", "sent"].includes(f.role)
            && !(f.role === "inbox" && Mail.folder === -1 && Mail.query === "")
    }
    function carry(conv) {
        const convs = picked[conv] ? Object.keys(picked).map(Number) : [conv]
        const owners = convs.map(c => accountFor(c))
        carriedFrom = owners.every(o => o === owners[0]) ? owners[0] : null
        carried = convs
    }
    function dropMail() {
        const f = dropFolder, convs = carried
        carried = []
        if (!f) return
        if (!canTake(f)) {
            if (carriedFrom === null) toast.show(qsTr("These are from different accounts. Move one account's mail at a time."))
            else if (f.id > 0 && f.account !== carriedFrom) toast.show(qsTr("Mail can only move within its own account."))
            return
        }
        const by = {inbox: "inbox", trash: "trash", spam: "spam", archive: "archive"}[f.role]
        if (by) act(by, null, convs); else act("move", f.id, convs)
    }
    // ---- folders
    readonly property var hidden: Mail.settings.hiddenFolders ?? []
    function readAll(folder) {
        Mail.call("read_all", {folder: folder}, (r, e) => toast.show(e || (r.count === 1 ? qsTr("1 conversation marked as read") : qsTr("%1 conversations marked as read").arg(r.count))))
    }
    function hideFolder(folder, hide) {
        const rest = hidden.filter(id => id !== folder.id)
        Mail.saveSettings({hiddenFolders: hide ? rest.concat([folder.id]) : rest})
        if (hide) {
            if (Mail.folder === folder.id) goTo(-1)
            toast.show(qsTr("%1 is hidden. Settings can show it again.").arg(folder.name), () => hideFolder(folder, false))
        }
    }
    function emptyFolder(folder) {
        Mail.call("empty_folder", {folder: folder.id}, (r, e) => {
            if (e) { toast.show(e); return }
            if (Mail.folder === folder.id) reader.clear()
            toast.show(qsTr("%1 emptied").arg(folder.name), () => Mail.call("undo", {batch: r.batch}, (r, e) => { if (e) toast.show(e) }))
        })
    }
    function changeFolder(what, args, done) {
        toast.show(qsTr("Asking the mail server…"))
        Mail.call(what + "_folder", args, (r, e) => toast.show(e || done))
        if (what === "delete" && Mail.folder === args.folder) goTo(-1)
    }
    function checkMail() { Mail.call("check", {}, () => toast.show(qsTr("Checking for new mail"))) }
    function addAccount() { signIn.show("") }
    function signInAgain(email) { signIn.show(email) }
    function openSettings(page, account) { settings.show(page, account) }
    function placeAccount(id, index) {
        const ids = accounts.map(a => a.id), values = {}
        // Until one is chosen, new messages come from the first account. That shouldn't change with the order.
        if (!ids.includes(Mail.settings.defaultAccount)) values.defaultAccount = ids[0]
        values.accountOrder = ids.filter(i => i !== id)
        values.accountOrder.splice(index, 0, id)
        Mail.saveSettings(values)
    }
    function askRemoval(account) { removal.account = account; removal.open() }

    function snooze(until, convs, apart) {
        convs = convs ?? targets()
        if (convs.length === 0 || (inOutbox && !apart)) return
        if (until > 0) leave(convs); else unpick(convs)
        Mail.call("snooze", {convs: convs, until: until}, () => toast.show(until > 0 ? qsTr("Snoozed until %1").arg(Mail.soon(until)) : qsTr("Back in the inbox"),
            until > 0 ? () => Mail.call("snooze", {convs: convs, until: 0}) : null))
    }
    // [label, unix time] for the snooze and send-later menus.
    function laterTimes() {
        const at = (days, hour) => { const d = new Date(); d.setDate(d.getDate() + days); d.setHours(hour, 0, 0, 0); return Math.floor(d / 1000) }
        const now = new Date(), day = now.getDay(), out = []
        out.push([qsTr("In 3 hours"), Math.floor(now / 1000) + 3 * 3600])
        if (now.getHours() < 17) out.push([qsTr("This evening"), at(0, 18)])
        out.push([qsTr("Tomorrow morning"), at(1, 8)])
        if (day < 5 && day > 0) out.push([qsTr("Saturday morning"), at(6 - day, 9)])
        out.push([qsTr("Monday morning"), at(((8 - day) % 7) || 7, 8)])
        out.push([qsTr("In a week"), at(7, 8)])
        return out
    }

    // ---- conversations in windows of their own
    Component { id: messageWindow; MessageWindow {} }
    property var messageWindows: [] // held for as long as they are open, like the composers below
    function popOut(mail) {
        if (!mail || inOutbox) return
        const open = messageWindows.find(w => w.conv === mail.conv)
        if (open) { open.show(); open.raise(); open.requestActivate(); return }
        const w = messageWindow.createObject(null, {host: window, view: view, role: viewFolder?.role ?? ""})
        messageWindows = messageWindows.concat([w])
        w.finished.connect(() => { messageWindows = messageWindows.filter(m => m !== w) })
        w.load(mail)
    }
    function popOutOpen() {
        if (reader.mail) popOut({conv: reader.conv, id: reader.mail.id, seen: true})
        else if (list.currentIndex >= 0) popOut(Mail.messages.at(list.currentIndex))
    }
    function ownerOf(mail) { return accounts.length > 1 && mail ? accounts.find(a => a.id === mail.account)?.email ?? "" : "" }

    // ---- writing
    Component { id: composeWindow; Compose { onSendQueued: (draft, due) => window.queued(draft, due); onDiscarded: draft => window.dropDrafts([-draft]); onStored: draft => toast.show(qsTr("Saved in Drafts and outbox"), null, {text: qsTr("Open"), run: () => window.reopen(draft)}) } }
    // A clicked address waits here until an account is ready to write from.
    property var linkDraft: null
    function composeLink() {
        if (!linkDraft || Mail.accounts.length === 0) return
        const d = linkDraft
        linkDraft = null
        compose(d)
    }
    // Held here for as long as they are open: a window that nothing refers to can be
    // garbage collected, and would vanish while someone is writing in it.
    property var composers: []
    function reopen(draftId) { Mail.call("draft", {draftId: draftId}, (r, e) => { if (e) toast.show(e); else compose(r.draft, draftId) }) }
    function compose(draft, draftId, source, mode) {
        const w = composeWindow.createObject(null, {draftId: draftId ?? -1})
        composers = composers.concat([w])
        w.finished.connect(() => { composers = composers.filter(c => c !== w) })
        w.load(draft ?? {}, source, mode)
        return w
    }
    function reply(mode, id = reader.mail?.id) {
        if (!id) return
        Mail.call("reply", {message: id, mode: mode}, (r, error) => {
            if (error) toast.show(error); else compose(r.draft, r.draftId, id, mode)
        })
    }
    function openDraft(row) {
        const d = Mail.messages.at(row).draft
        const load = () => Mail.call("draft", {draftId: d}, (r, e) => { if (e) toast.show(e); else compose(r.draft, d) })
        if (Mail.messages.at(row).state === "queued") Mail.call("cancel_send", {draftId: d}, (r, e) => { if (e) toast.show(e); else load() })
        else load()
    }
    function queued(draftId, due) {
        const wait = due - Date.now() / 1000
        const undo = () => Mail.call("cancel_send", {draftId: draftId}, (r, e) => {
            if (e) { toast.show(e); return }
            Mail.call("draft", {draftId: draftId}, (r, e) => { if (!e) compose(r.draft, draftId) })
        })
        toast.show(wait > 90 ? qsTr("Will be sent %1").arg(Mail.soon(due)) : qsTr("Sending"), undo)
    }

    // ---- every command, once: used by shortcuts, the palette and the help list
    // Used only while writing, so they're listed but not run from here.
    readonly property var writing: [
        {name: qsTr("Send"), keys: ["Ctrl+Enter"]},
        {name: qsTr("Save and close"), keys: ["Esc"]},
        {name: qsTr("Add Cc"), keys: ["Ctrl+Shift+C"]},
        {name: qsTr("Add Bcc"), keys: ["Ctrl+Shift+B"]},
        {name: qsTr("Attach files"), keys: ["Ctrl+Shift+A"]},
        {name: qsTr("Bold, italic, underline"), keys: ["Ctrl+B, Ctrl+I, Ctrl+U"]},
        {name: qsTr("Strikethrough"), keys: ["Ctrl+Shift+X"]},
        {name: qsTr("Numbered list"), keys: ["Ctrl+Shift+7"]},
        {name: qsTr("Bulleted list"), keys: ["Ctrl+Shift+8"]},
        {name: qsTr("Quote"), keys: ["Ctrl+Shift+9"]},
        {name: qsTr("Link"), keys: ["Ctrl+K"]},
        {name: qsTr("Paste without formatting"), keys: ["Ctrl+Shift+V"]},
        {name: qsTr("Reach the format buttons from the message"), keys: ["Shift+Tab"]},
    ]
    readonly property var commands: [
        {name: qsTr("New message"), keys: ["C", "Ctrl+N"], run: () => compose()},
        {name: qsTr("Reply"), keys: ["R"], run: () => reply("reply")},
        {name: qsTr("Reply to all"), keys: ["A"], run: () => reply("all")},
        {name: qsTr("Forward"), keys: ["F"], run: () => reply("forward")},
        {name: qsTr("Open in new window"), keys: ["O"], run: () => popOutOpen()},
        {name: qsTr("Archive"), keys: ["E"], run: () => act("archive")},
        {name: qsTr("Delete"), keys: ["#", "Del"], run: () => act("trash")},
        {name: qsTr("Snooze"), keys: ["H"], run: () => commandBox.showTimes()},
        {name: qsTr("Star or unstar"), keys: ["S"], run: () => toggle("flagged", "unstar", "star")},
        {name: qsTr("Mark read or unread"), keys: ["U"], run: () => toggle("seen", "unread", "read")},
        {name: qsTr("Mark as spam"), keys: ["!"], run: () => act("spam")},
        {name: qsTr("Move to Inbox"), keys: ["Shift+I"], run: () => Mail.folder === -2 ? snooze(0) : act("inbox")},
        {name: qsTr("Move to folder"), keys: ["V"], run: () => commandBox.showFolders()},
        {name: qsTr("Undo"), keys: ["Z", "Ctrl+Z"], run: () => toast.undo()},
        {name: qsTr("Next conversation"), keys: ["J", "Down"], run: () => step(1)},
        {name: qsTr("Previous conversation"), keys: ["K", "Up"], run: () => step(-1)},
        {name: qsTr("Scroll down"), keys: ["Space", "PgDown"], still: true, run: () => reader.scrollPage(1)},
        {name: qsTr("Scroll up"), keys: ["Shift+Space", "PgUp"], still: true, run: () => reader.scrollPage(-1)},
        {name: qsTr("Start of the message"), keys: ["Home"], still: true, run: () => reader.scrollTo(0)},
        {name: qsTr("End of the message"), keys: ["End"], still: true, run: () => reader.scrollTo(-1)},
        {name: qsTr("Next message in conversation"), keys: ["N"], run: () => reader.stepPart(1)},
        {name: qsTr("Previous message in conversation"), keys: ["P"], run: () => reader.stepPart(-1)},
        {name: qsTr("Select conversation"), keys: ["X"], run: () => pick(list.currentIndex)},
        {name: qsTr("Select all"), keys: ["Ctrl+A"], run: () => selectAll()},
        {name: qsTr("Clear selection"), keys: ["Esc"], run: () => { if (reader.previewing) reader.closePreview(); else picked = {} }},
        {name: qsTr("Pin or unpin"), keys: ["Shift+P"], run: () => { const t = targets(); pin(t, !t.every(c => stateOf(c).pinned)) }},
        {name: qsTr("Mute or unmute"), keys: ["Shift+M"], run: () => { const t = targets(); mute(t, !t.every(c => stateOf(c).muted)) }},
        {name: qsTr("Block sender"), keys: [], run: () => askBlock(reader.mail)},
        {name: qsTr("Find in message"), keys: ["Ctrl+F"], run: () => reader.find()},
        {name: qsTr("Print"), keys: ["Ctrl+P"], run: () => reader.printMail()},
        {name: qsTr("Save this search"), keys: [], run: () => { if (Mail.query !== "" && !searchSaved) folderMenu.nameSearch(Mail.query, "") }},
        {name: qsTr("Search"), keys: ["/"], run: () => { search.forceActiveFocus(); search.selectAll() }},
        {name: qsTr("Summarise with local AI"), keys: ["M"], run: () => reader.summarise()},
        {name: qsTr("Draft a reply with local AI"), keys: ["Shift+R"], run: () => reader.draftReply()},
        {name: qsTr("Unsubscribe"), keys: ["Shift+U"], run: () => askUnsubscribe()},
        {name: qsTr("Show images"), keys: ["I"], run: () => reader.showImages()},
        {name: qsTr("Go to Inbox"), keys: ["G"], run: () => goTo(-1)},
        {name: qsTr("Go to Snoozed"), keys: [], run: () => goTo(-2)},
        {name: qsTr("Go to Drafts and outbox"), keys: [], run: () => goTo(-3)},
        {name: qsTr("All commands"), keys: ["Ctrl+K", "?"], run: () => commandBox.showCommands()},
        {name: qsTr("Check for new mail"), keys: ["F5"], run: () => checkMail()},
        {name: qsTr("Mark this folder as read"), keys: [], run: () => {
            if (Mail.query !== "" || Mail.folder < -1) return
            folderMenu.readAll(viewFolder ?? {id: -1, name: qsTr("Inbox"), unread: Mail.folders.filter(f => f.role === "inbox").reduce((n, f) => n + f.unread, 0)})
        }},
        {name: qsTr("New folder"), keys: [], run: () => { if (accounts.length > 0) folderMenu.create(viewFolder?.account ?? accounts[0].id, null) }},
        {name: qsTr("Settings"), keys: ["Ctrl+,"], run: () => settings.show()},
        {name: qsTr("Add an account"), keys: [], run: () => signIn.show("")},
        {name: qsTr("Quit"), keys: ["Ctrl+Q"], run: () => Qt.quit()}
    ]
    function goTo(folder) { search.clear(); Mail.showFolder(folder) }
    readonly property bool typing: search.activeFocus || signIn.visible || commandBox.visible || settings.visible || removal.visible || folderMenu.busy || rowMenu.visible || reader.typing
    // Space presses a button reached with Tab, and scrolls the message otherwise.
    readonly property bool onControl: activeFocusItem instanceof QQC2.AbstractButton && activeFocusItem.visualFocus && !list.activeFocus
    Instantiator {
        model: window.commands
        Shortcut {
            required property var modelData
            sequences: modelData.keys
            enabled: !window.typing && !(modelData.still && window.onControl)
            onActivated: modelData.run()
        }
    }

    Component.onCompleted: {
        width = Math.max(minimumWidth, Math.min(layout.width, Math.max(1240, Screen.desktopAvailableWidth)))
        height = Math.max(minimumHeight, Math.min(layout.height, Math.max(780, Screen.desktopAvailableHeight)))
        if (layout.maximized) showMaximized()
        Mail.showFolder(-1)
        if (StartMessage >= 0) reader.openMessage(StartMessage)
    }
    Connections {
        target: Mail
        function onOpenRequested(id) {
            if (id >= 0) reader.openMessage(id)
            window.show()
            window.raise()
            window.requestActivate()
        }
        function onComposeRequested(draft) { window.linkDraft = draft; window.composeLink() }
        function onStateChanged() { window.composeLink() }
        function onViewChanged() { list.currentIndex = -1; window.picked = {} }
        // The open message keeps its place when it is also in the new list.
        function onLoadedChanged() { if (Mail.loaded && list.currentIndex < 0 && reader.conv >= 0) list.currentIndex = Mail.messages.indexOf(reader.conv) }
        function onSent() { toast.show(qsTr("Sent")) }
        function onSendFailed(subject, error) { toast.show(qsTr("\"%1\" wasn't sent. %2").arg(subject).arg(error)) }
        function onNoReply(subject) { toast.show(qsTr("No reply yet: %1").arg(subject)) }
    }

    Connections {
        target: Mail.messages
        function onDataChanged() { window.refreshOpen() }
        function onCountChanged() { window.refreshOpen() }
    }

    QQC2.SplitView {
        // Older KDE styles give these keys to a hidden text menu too, and Qt then runs neither.
        function claimed(event) {
            if (window.typing) return null
            if (event.key === Qt.Key_A && event.modifiers === Qt.ControlModifier) return () => window.selectAll()
            if (event.key === Qt.Key_Z && event.modifiers === Qt.ControlModifier) return () => toast.undo()
            if (event.key === Qt.Key_Delete && event.modifiers === Qt.NoModifier) return () => window.act("trash")
            return null
        }
        Keys.onShortcutOverride: event => event.accepted = claimed(event) !== null
        Keys.onPressed: event => {
            const run = claimed(event)
            event.accepted = run !== null
            if (run) run()
        }
        anchors.fill: parent
        onResizingChanged: if (!resizing) keepLayout.restart()
        visible: Mail.ready && window.accounts.length > 0

        // ---- folders
        Rectangle {
            id: folderPane
            QQC2.SplitView.preferredWidth: layout.folders
            QQC2.SplitView.minimumWidth: 160
            Kirigami.Theme.colorSet: Kirigami.Theme.Window
            Kirigami.Theme.inherit: false
            color: Kirigami.Theme.backgroundColor

            ColumnLayout {
                anchors.fill: parent
                spacing: 0
                QQC2.Button {
                    Layout.fillWidth: true
                    Layout.margins: Kirigami.Units.largeSpacing
                    Layout.bottomMargin: 0
                    icon.name: "mail-message-new"
                    text: qsTr("New message")
                    onClicked: window.compose()
                }
                ListView {
                    id: folderList
                    objectName: "folderList"
                    Layout.fillWidth: true
                    Layout.fillHeight: true
                    Layout.topMargin: Kirigami.Units.smallSpacing
                    clip: true
                    boundsBehavior: Flickable.StopAtBounds
                    // The mouse moves accounts here; the wheel and touch still scroll. Qt before 6.9 lacks this.
                    Component.onCompleted: if ("acceptedButtons" in this) this["acceptedButtons"] = Qt.NoButton
                    // Every row exists, so an account can be dropped past the visible part.
                    cacheBuffer: 100000
                    // New counts rebuild this list, which would otherwise scroll it back to the top.
                    onRowsChanged: if (moving < 0) refresh()
                    function refresh() {
                        const y = contentY
                        model = rows
                        forceLayout()
                        contentY = Math.max(0, Math.min(y, contentHeight - height))
                    }
                    // ---- dragging an account to another place
                    property double moving: -1
                    property int target: -1 // the account it would go in front of
                    property real pointer: 0 // from the top of the visible part
                    readonly property int from: window.accounts.findIndex(a => a.id === moving)
                    readonly property bool moves: moving >= 0 && target >= 0 && target !== from && target !== from + 1
                    property real lineY: 0
                    function aim() {
                        const tops = model.map((r, i) => r.header ? itemAtIndex(i)?.y ?? 0 : -1).filter(y => y >= 0)
                        const end = contentHeight + originY, y = contentY + pointer
                        // Each account's folders belong to it, so the middle of the whole block decides.
                        target = tops.filter((top, i) => (top + (tops[i + 1] ?? end)) / 2 < y).length
                        lineY = Math.min(tops[target] ?? end, end - 3)
                    }
                    function drop() {
                        const id = moving, to = moves ? target - (target > from ? 1 : 0) : -1
                        moving = -1
                        refresh()
                        if (to >= 0) window.placeAccount(id, to)
                    }
                    Timer {
                        readonly property int edge: Kirigami.Units.gridUnit * 2
                        readonly property int way: folderList.pointer < edge ? -1 : folderList.pointer > folderList.height - edge ? 1 : 0
                        interval: 16
                        repeat: true
                        running: folderList.moving >= 0 && way !== 0
                        onTriggered: {
                            const top = folderList.originY, most = Math.max(top, top + folderList.contentHeight - folderList.height)
                            folderList.contentY = Math.max(top, Math.min(most, folderList.contentY + way * 6))
                            folderList.aim()
                        }
                    }
                    Rectangle {
                        parent: folderList.contentItem
                        objectName: "dropLine"
                        visible: folderList.moves
                        z: 10
                        x: Kirigami.Units.smallSpacing
                        y: folderList.lineY
                        width: folderList.width - 2 * x
                        height: 3
                        radius: 1.5
                        color: Kirigami.Theme.highlightColor
                    }
                    readonly property var closed: Mail.settings.closedAccounts ?? []
                    function folderUnder(at) {
                        const p = mapFromItem(null, at.x, at.y)
                        if (p.x < 0 || p.x >= width || p.y < 0 || p.y >= height) return null
                        const row = model[indexAt(p.x + contentX, p.y + contentY)]
                        return row && !row.header ? row : null
                    }
                    function fold(account) {
                        const rest = closed.filter(id => id !== account)
                        Mail.saveSettings({closedAccounts: rest.length === closed.length ? rest.concat([account]) : rest})
                    }
                    readonly property var rows: {
                        const rows = []
                        const inboxes = Mail.folders.filter(f => f.role === "inbox")
                        rows.push({id: -1, name: qsTr("Inbox"), role: "inbox",
                                   unread: inboxes.reduce((n, f) => n + f.unread, 0)})
                        rows.push({id: -2, name: qsTr("Snoozed"), role: "snoozed", unread: Mail.counts.snoozed ?? 0})
                        rows.push({id: -3, name: qsTr("Drafts and outbox"), role: "outbox", unread: Mail.counts.outbox ?? 0, alert: (Mail.counts.failed ?? 0) > 0})
                        for (const s of window.searches) rows.push({id: -100, name: s.name, role: "search", unread: 0, query: s.query})
                        for (const a of window.accounts) {
                            const shut = closed.includes(a.id)
                            rows.push({header: a.email, state: a.state, detail: a.detail, account: a.id, shut: shut,
                                       unread: window.accounts.length > 1 ? inboxes.filter(f => f.account === a.id).reduce((n, f) => n + f.unread, 0) : 0})
                            if (shut) continue
                            for (const f of Mail.folders)
                                if (f.account === a.id && !window.hidden.includes(f.id) && (f.role !== "inbox" || window.accounts.length > 1)) rows.push(f)
                        }
                        return rows
                    }
                    delegate: Loader {
                        required property var modelData
                        width: ListView.view.width
                        sourceComponent: modelData.header ? accountHeader : folderRow
                        Component {
                            id: accountHeader
                            ListRow {
                                id: head
                                objectName: "accountHead"
                                opacity: folderList.moving === modelData.account ? 0.5 : 1
                                DragHandler {
                                    target: null
                                    enabled: window.accounts.length > 1
                                    acceptedDevices: PointerDevice.Mouse | PointerDevice.TouchPad
                                    grabPermissions: PointerHandler.CanTakeOverFromAnything
                                    cursorShape: active ? Qt.ClosedHandCursor : undefined
                                    onActiveChanged: {
                                        if (active) folderList.moving = modelData.account
                                        else if (folderList.moving >= 0) folderList.drop()
                                    }
                                    onCentroidChanged: if (active && folderList.moving >= 0) {
                                        folderList.pointer = folderList.mapFromItem(null, centroid.scenePosition).y
                                        folderList.aim()
                                    }
                                }
                                readonly property string trouble: ({connecting: qsTr("Connecting"), waiting: qsTr("Locked"), offline: qsTr("Offline"), reconnect: qsTr("Sign in")})[modelData.state] ?? ""
                                // The space goes above, so a heading belongs to the folders under it.
                                topInset: Kirigami.Units.largeSpacing
                                topPadding: topInset
                                bottomInset: 0
                                bottomPadding: 0
                                rightPadding: Kirigami.Units.largeSpacing
                                onClicked: folderList.fold(modelData.account)
                                TapHandler { acceptedButtons: Qt.RightButton; onTapped: point => folderMenu.showAccount(modelData, parent, point.position) }
                                Accessible.name: [modelData.header, trouble || qsTr("Connected"), modelData.unread > 0 ? qsTr("%1 unread").arg(modelData.unread) : "",
                                                  modelData.shut ? qsTr("Folders hidden") : qsTr("Folders shown")].filter(t => t).join(", ")
                                QQC2.ToolTip.visible: hovered
                                QQC2.ToolTip.delay: Kirigami.Units.toolTipDelay
                                QQC2.ToolTip.text: modelData.header + "\n" + (modelData.state === "live" ? qsTr("Connected. New mail arrives as it's sent.") : modelData.detail || qsTr("Connecting"))
                                contentItem: RowLayout {
                                    spacing: Kirigami.Units.smallSpacing
                                    Kirigami.Icon {
                                        source: modelData.shut ? "go-next-symbolic" : "go-down-symbolic"
                                        implicitWidth: Kirigami.Units.iconSizes.small
                                        implicitHeight: implicitWidth
                                    }
                                    QQC2.Label {
                                        Layout.fillWidth: true
                                        text: modelData.header
                                        elide: Text.ElideMiddle
                                        opacity: 0.8
                                        font: Kirigami.Theme.smallFont
                                    }
                                    QQC2.Label {
                                        visible: head.trouble !== ""
                                        text: head.trouble
                                        font: Kirigami.Theme.smallFont
                                    }
                                    QQC2.Label {
                                        visible: head.trouble === "" && modelData.unread > 0
                                        text: modelData.unread
                                        opacity: 0.8
                                        font: Kirigami.Theme.smallFont
                                    }
                                    Rectangle {
                                        implicitWidth: 8; implicitHeight: 8; radius: 4
                                        color: head.trouble === "" ? Kirigami.Theme.positiveTextColor
                                             : modelData.state === "reconnect" ? Kirigami.Theme.negativeTextColor : Kirigami.Theme.neutralTextColor
                                    }
                                    QQC2.ToolButton {
                                        Layout.preferredHeight: Kirigami.Units.gridUnit * 1.5
                                        Layout.preferredWidth: Layout.preferredHeight
                                        icon.name: "overflow-menu"
                                        display: QQC2.AbstractButton.IconOnly
                                        text: qsTr("Account options")
                                        onClicked: folderMenu.showAccount(modelData, this, Qt.point(0, height))
                                    }
                                }
                            }
                        }
                        Component {
                            id: folderRow
                            ListRow {
                                highlighted: modelData.query ? Mail.query === modelData.query : Mail.query === "" && Mail.folder === modelData.id
                                outlined: visualFocus || window.dropFolder === modelData && window.canTake(modelData)
                                Accessible.name: modelData.name + (modelData.unread > 0 ? ", " + modelData.unread : "")
                                onClicked: modelData.query ? window.openSearch(modelData.query) : window.goTo(modelData.id)
                                TapHandler { acceptedButtons: Qt.RightButton; onTapped: point => modelData.query ? folderMenu.showSearch(modelData, parent, point.position) : folderMenu.showFolder(modelData, parent, point.position) }
                                icon.name: ({inbox: "mail-folder-inbox", sent: "mail-folder-sent", drafts: "document-edit",
                                             all: "archive-insert", spam: "mail-mark-junk", trash: "user-trash",
                                             starred: "starred-symbolic", important: "mail-mark-important",
                                             archive: "archive-insert", snoozed: "clock", outbox: "mail-folder-outbox", search: "edit-find-mail"})[modelData.role] ?? "folder"
                                contentItem: RowLayout {
                                    spacing: Kirigami.Units.smallSpacing
                                    Kirigami.Icon {
                                        source: parent.parent.icon.name
                                        implicitWidth: Kirigami.Units.iconSizes.small
                                        implicitHeight: implicitWidth
                                    }
                                    QQC2.Label {
                                        Layout.fillWidth: true
                                        text: modelData.name
                                        elide: Text.ElideRight
                                        font.bold: modelData.role === "inbox" && modelData.unread > 0
                                    }
                                    QQC2.Label {
                                        visible: modelData.unread > 0 && !["trash", "spam", "all", "sent", "archive"].includes(modelData.role)
                                        text: modelData.unread
                                        color: modelData.alert ? Kirigami.Theme.negativeTextColor : Kirigami.Theme.textColor
                                        opacity: 0.75
                                        font: Kirigami.Theme.smallFont
                                    }
                                }
                            }
                        }
                    }
                }
                RowLayout {
                    Layout.margins: Kirigami.Units.smallSpacing
                    QQC2.ToolButton { objectName: "settingsButton"; icon.name: "configure"; text: qsTr("Settings"); onClicked: settings.show(); QQC2.ToolTip.visible: hovered; QQC2.ToolTip.text: qsTr("Settings (Ctrl+,)") }
                    QQC2.ToolButton {
                        icon.name: "view-refresh"
                        display: QQC2.AbstractButton.IconOnly
                        text: qsTr("Check for new mail (F5)")
                        onClicked: window.checkMail()
                        QQC2.ToolTip.visible: hovered
                        QQC2.ToolTip.text: text
                    }
                    Item { Layout.fillWidth: true }
                    QQC2.ToolButton {
                        icon.name: "configure-shortcuts"
                        display: QQC2.AbstractButton.IconOnly
                        text: qsTr("All commands (Ctrl+K)")
                        onClicked: commandBox.showCommands()
                        QQC2.ToolTip.visible: hovered
                        QQC2.ToolTip.text: text
                    }
                }
            }
        }

        // ---- messages
        Rectangle {
            id: messagePane
            QQC2.SplitView.preferredWidth: layout.messages
            QQC2.SplitView.minimumWidth: 300
            Kirigami.Theme.colorSet: Kirigami.Theme.View
            Kirigami.Theme.inherit: false
            color: Kirigami.Theme.backgroundColor

            ColumnLayout {
                anchors.fill: parent
                spacing: 0
                RowLayout {
                Layout.fillWidth: true
                Layout.margins: Kirigami.Units.largeSpacing
                spacing: Kirigami.Units.smallSpacing
                Kirigami.SearchField {
                    id: search
                    Layout.fillWidth: true
                    placeholderText: qsTr("Search all mail")
                    // Ctrl+F finds words in the open message instead. Which of the two exists depends on the KDE version.
                    Component.onCompleted: {
                        if ("focusSequences" in this) this["focusSequences"] = []
                        else if ("focusSequence" in this) this["focusSequence"] = ""
                    }
                    autoAccept: false
                    onTextChanged: searchDelay.restart()
                    onAccepted: { Mail.search(text); window.openAt(0); list.forceActiveFocus() }
                    Keys.onEscapePressed: { clear(); Mail.search(""); list.forceActiveFocus() }
                    Keys.onDownPressed: { list.forceActiveFocus(); window.openAt(0) }
                    Timer { id: searchDelay; interval: 60; onTriggered: if (search.text.trim() !== Mail.query) Mail.search(search.text) }
                }
                QQC2.ToolButton {
                    objectName: "saveSearch"
                    visible: Mail.query !== "" && !window.searchSaved
                    icon.name: "bookmark-new"
                    display: QQC2.AbstractButton.IconOnly
                    text: qsTr("Save this search")
                    onClicked: folderMenu.nameSearch(Mail.query, "")
                    QQC2.ToolTip.visible: hovered
                    QQC2.ToolTip.text: qsTr("Keep this search in the list on the left")
                }
                }
                Kirigami.InlineMessage {
                    objectName: "updateBar"
                    readonly property string found: Mail.update.version ?? ""
                    Layout.fillWidth: true
                    Layout.leftMargin: Kirigami.Units.largeSpacing
                    Layout.rightMargin: Kirigami.Units.largeSpacing
                    Layout.bottomMargin: visible ? Kirigami.Units.largeSpacing : 0
                    visible: found !== "" && Mail.settings.updateSkipped !== found
                    text: qsTr("Lorikeet %1 is out.").arg(found)
                    actions: [
                        Kirigami.Action { text: qsTr("See what's new"); onTriggered: Mail.openLink(Mail.update.url) },
                        Kirigami.Action { text: qsTr("Not now"); onTriggered: Mail.saveSettings({updateSkipped: Mail.update.version}) }
                    ]
                }
                Kirigami.InlineMessage {
                    Layout.fillWidth: true
                    Layout.leftMargin: Kirigami.Units.largeSpacing
                    Layout.rightMargin: Kirigami.Units.largeSpacing
                    Layout.bottomMargin: visible ? Kirigami.Units.largeSpacing : 0
                    visible: !!window.problem || !Mail.connected
                    type: window.problem?.state === "reconnect" ? Kirigami.MessageType.Warning : Kirigami.MessageType.Information
                    text: !Mail.connected ? qsTr("Starting the mail service") : window.problemText()
                    actions: Kirigami.Action {
                        visible: !!window.problem && window.problem.state !== "waiting"
                        text: window.problem?.state === "reconnect" ? qsTr("Reconnect") : qsTr("Try now")
                        onTriggered: window.problem.state === "reconnect" ? signIn.show(window.problem.email) : Mail.retry()
                    }
                }
                // Filters, or what to do with the selection. Both take the same room, so the list never moves.
                Item {
                    Layout.fillWidth: true
                    Layout.leftMargin: Kirigami.Units.largeSpacing
                    Layout.rightMargin: Kirigami.Units.smallSpacing
                    Layout.bottomMargin: Kirigami.Units.smallSpacing
                    implicitHeight: Math.max(filters.implicitHeight, picks.implicitHeight)
                    readonly property bool picking: window.pickedCount > 0
                    readonly property bool filtering: Mail.query === "" && !window.inOutbox && !picking
                    visible: picking || filtering
                    clip: true
                    RowLayout {
                        id: filters
                        anchors { left: parent.left; verticalCenter: parent.verticalCenter }
                        spacing: 0
                        visible: parent.filtering
                        Repeater {
                            model: [["", qsTr("All")], ["people", qsTr("People")], ["lists", qsTr("Newsletters")], ["unread", qsTr("Unread")], ["starred", qsTr("Starred")]]
                            QQC2.ToolButton {
                                required property var modelData
                                text: modelData[1]
                                checkable: true
                                checked: Mail.filter === modelData[0]
                                onClicked: {
                                    Mail.setFilter(modelData[0])
                                    checked = Qt.binding(() => Mail.filter === modelData[0]) // a click replaces the binding
                                }
                            }
                        }
                    }
                    RowLayout {
                        id: picks
                        objectName: "selectionBar"
                        anchors { left: parent.left; right: parent.right; verticalCenter: parent.verticalCenter }
                        spacing: 0
                        visible: parent.picking
                        QQC2.ToolButton {
                            icon.name: "dialog-close"
                            display: QQC2.AbstractButton.IconOnly
                            text: qsTr("Clear selection")
                            onClicked: window.picked = {}
                            QQC2.ToolTip.visible: hovered
                            QQC2.ToolTip.text: qsTr("Clear selection (Esc)")
                        }
                        QQC2.Label { Layout.fillWidth: true; text: qsTr("%1 selected").arg(window.pickedCount); elide: Text.ElideRight }
                        QQC2.ToolButton { icon.name: "archive-insert"; text: qsTr("Archive"); visible: !window.inOutbox; onClicked: window.act("archive") }
                        QQC2.ToolButton { icon.name: "edit-delete"; text: qsTr("Delete"); onClicked: window.act("trash") }
                        QQC2.ToolButton {
                            icon.name: "overflow-menu"
                            display: QQC2.AbstractButton.IconOnly
                            text: qsTr("More for the selection")
                            onClicked: pickMenu.popup(this, 0, height)
                            QQC2.ToolTip.visible: hovered
                            QQC2.ToolTip.text: text
                            QQC2.Menu {
                                id: pickMenu
                                component PickEntry: QQC2.MenuItem { visible: !window.inOutbox; height: visible ? implicitHeight : 0 }
                                QQC2.MenuItem { icon.name: "edit-select-all"; text: qsTr("Select all"); onTriggered: window.selectAll() }
                                PickEntry { icon.name: "mail-mark-read"; text: qsTr("Mark as read"); onTriggered: window.act("read") }
                                PickEntry { icon.name: "mail-mark-unread"; text: qsTr("Mark as unread"); onTriggered: window.act("unread") }
                                PickEntry { icon.name: "starred-symbolic"; text: qsTr("Star"); onTriggered: window.act("star") }
                                PickEntry { icon.name: "clock"; text: qsTr("Snooze…"); onTriggered: commandBox.showTimes() }
                                PickEntry { icon.name: "folder"; text: qsTr("Move to folder…"); onTriggered: commandBox.showFolders() }
                                PickEntry { icon.name: "pin"; text: qsTr("Pin to the top"); onTriggered: window.pin(window.targets(), true) }
                                PickEntry { icon.name: "notifications-disabled"; text: qsTr("Mute"); onTriggered: window.mute(window.targets(), true) }
                                PickEntry { icon.name: "mail-mark-junk"; text: qsTr("Mark as spam"); onTriggered: window.act("spam") }
                            }
                        }
                    }
                }
                Kirigami.Separator { Layout.fillWidth: true }
                ListView {
                    id: list
                    objectName: "messageList"
                    Layout.fillWidth: true
                    Layout.fillHeight: true
                    clip: true
                    focus: true
                    reuseItems: true
                    cacheBuffer: 600
                    boundsBehavior: Flickable.StopAtBounds
                    highlightMoveDuration: 0
                    currentIndex: -1
                    // The mouse drags messages here; the wheel and touch still scroll. Qt before 6.9 lacks this.
                    Component.onCompleted: if ("acceptedButtons" in this) this["acceptedButtons"] = Qt.NoButton
                    model: Mail.messages
                    QQC2.ScrollBar.vertical: QQC2.ScrollBar { id: listBar }
                    onContentYChanged: if (contentHeight - contentY - height < 1500) Mail.loadMore()

                    Kirigami.PlaceholderMessage {
                        id: nothing
                        anchors.centerIn: parent
                        width: parent.width - Kirigami.Units.gridUnit * 4
                        visible: Mail.loaded && list.count === 0
                        // [icon, heading, explanation]
                        readonly property var words: {
                            if (Mail.query !== "") return ["search", qsTr("No messages match"), qsTr("Try fewer words, or from:name, subject:word, is:unread, is:pinned, has:attachment, after:2026-01-31.")]
                            if (Mail.filter === "people") return ["mail-read", qsTr("No mail from people here"), ""]
                            if (Mail.filter === "lists") return ["mail-read", qsTr("No newsletters here"), ""]
                            if (Mail.filter === "unread") return ["mail-read", qsTr("No unread mail here"), ""]
                            if (Mail.filter === "starred") return ["starred-symbolic", qsTr("No starred mail here"), qsTr("Press S on a message to star it.")]
                            if (Mail.folder === -2) return ["clock", qsTr("Nothing is snoozed"), qsTr("Press H on a message to have it come back later.")]
                            if (Mail.folder === -3) return ["document-edit", qsTr("No drafts"), qsTr("Unfinished and scheduled messages wait here.")]
                            if (Mail.folder === -1 || window.viewFolder?.role === "inbox") return ["mail-read", qsTr("Your inbox is clear"), qsTr("New mail appears here by itself.")]
                            return ["folder", qsTr("This folder is empty"), ""]
                        }
                        icon.name: words[0]
                        text: words[1]
                        explanation: words[2]
                        helpfulAction: Kirigami.Action {
                            enabled: Mail.query === "" && Mail.filter !== ""
                            visible: enabled
                            text: qsTr("Show all mail")
                            onTriggered: Mail.setFilter("")
                        }
                    }

                    delegate: ListRow {
                        id: row
                        required property int index
                        required property var mail
                        width: ListView.view.width - (listBar.visible ? listBar.width : 0)
                        height: Math.round(Kirigami.Units.gridUnit * (Mail.settings.compact ? 2.8 : 3.9))
                        readonly property string account: window.mixed ? window.accountNames[mail.account] ?? "" : ""
                        readonly property real quiet: highlighted ? 0.85 : 0.7
                        highlighted: ListView.isCurrentItem || !!window.picked[mail.conv]
                        outlined: (ListView.isCurrentItem && list.activeFocus) || (rowMenu.visible && rowMenu.mail.conv === mail.conv)
                        onClicked: choose()
                        onDoubleClicked: if (window.viewFolder?.role === "drafts" && Mail.query === "") return
                                         else if (keys.modifiers & (Qt.ShiftModifier | Qt.ControlModifier)) choose(); else window.popOut(mail)
                        function choose() {
                            list.forceActiveFocus()
                            if (keys.modifiers & Qt.ShiftModifier) window.pickTo(index)
                            else if (keys.modifiers & Qt.ControlModifier) window.pick(index)
                            else if (window.inOutbox) window.openDraft(index)
                            else if (window.viewFolder?.role === "drafts" && Mail.query === "") { list.currentIndex = index; window.editDraft(mail.id) }
                            else window.openAt(index, false, true)
                        }
                        TapHandler { acceptedButtons: Qt.RightButton; onTapped: point => rowMenu.show(row.mail, row, point.position) }
                        opacity: window.carried.includes(mail.conv) ? 0.5 : 1
                        DragHandler {
                            target: null
                            enabled: !window.inOutbox
                            acceptedDevices: PointerDevice.Mouse | PointerDevice.TouchPad
                            grabPermissions: PointerHandler.CanTakeOverFromAnything
                            cursorShape: active ? (window.canTake(window.dropFolder) ? Qt.DragMoveCursor : Qt.ClosedHandCursor) : undefined
                            onActiveChanged: {
                                if (active) window.carry(row.mail.conv)
                                else if (window.carried.length > 0) window.dropMail()
                            }
                            onCentroidChanged: if (active) window.carriedAt = centroid.scenePosition
                        }
                        TapHandler { id: keys; property int modifiers: 0; acceptedButtons: Qt.LeftButton; gesturePolicy: TapHandler.DragThreshold; onPressedChanged: if (pressed) modifiers = point.modifiers }
                        Accessible.name: (mail.seen ? "" : qsTr("Unread, ")) + sender.text + ", " + mail.subject + (account ? ", " + account : "")
                        contentItem: Item {
                            Rectangle {
                                anchors.verticalCenter: sender.verticalCenter
                                width: 8; height: 8; radius: 4
                                visible: !row.mail.seen
                                color: Kirigami.Theme.highlightColor
                            }
                            QQC2.Label {
                                id: sender
                                anchors { left: parent.left; leftMargin: 16; right: date.left; rightMargin: 8; top: parent.top }
                                text: (row.mail.fromName || row.mail.fromAddr || qsTr("(unknown sender)")) + (row.mail.count > 1 ? "  " + row.mail.count : "")
                                textFormat: Text.PlainText
                                elide: Text.ElideRight
                                font.bold: !row.mail.seen
                            }
                            QQC2.Label {
                                id: date
                                anchors { right: parent.right; baseline: sender.baseline }
                                readonly property string at: row.mail.until ? qsTr("until %1").arg(Mail.soon(row.mail.until))
                                    : row.mail.state === "queued" ? qsTr("sends %1").arg(Mail.soon(row.mail.due))
                                    : row.mail.state === "failed" || row.mail.state === "unsure" ? qsTr("not sent")
                                    : row.mail.state === "sending" ? qsTr("sending") : Mail.when(row.mail.date)
                                text: row.account ? row.account + " · " + at : at
                                color: row.mail.error ? Kirigami.Theme.negativeTextColor : Kirigami.Theme.textColor
                                font: Kirigami.Theme.smallFont
                                opacity: row.quiet
                            }
                            QQC2.Label {
                                id: subject
                                anchors { left: sender.left; right: marks.left; rightMargin: 4; top: sender.bottom }
                                text: row.mail.subject || qsTr("(no subject)")
                                textFormat: Text.PlainText
                                maximumLineCount: 1
                                elide: Text.ElideRight
                                font.bold: !row.mail.seen
                            }
                            Row {
                                id: marks
                                anchors { right: parent.right; verticalCenter: subject.verticalCenter }
                                Kirigami.Icon { visible: !!row.mail.muted; source: "notifications-disabled"; width: 16; height: 16; opacity: 0.7 }
                                Kirigami.Icon { visible: !!row.mail.pinned; source: "pin"; width: 16; height: 16 }
                                Kirigami.Icon { visible: row.mail.hasFiles; source: "mail-attachment"; width: 16; height: 16 }
                                Kirigami.Icon { visible: row.mail.flagged; source: "starred-symbolic"; width: 16; height: 16; color: Kirigami.Theme.neutralTextColor }
                            }
                            QQC2.Label {
                                anchors { left: sender.left; right: parent.right; top: subject.bottom }
                                visible: !Mail.settings.compact
                                text: row.mail.error || row.mail.snippet
                                textFormat: Text.PlainText
                                maximumLineCount: 1
                                elide: Text.ElideRight
                                opacity: row.quiet
                            }
                        }
                    }
                }
            }
        }

        // ---- reading
        Reader {
            id: reader
            objectName: "reader"
            // The toolbar is about the message shown, whatever is selected in the list.
            onCommand: (name, arg) => {
                if (name === "reply") window.reply(arg)
                else if (name === "snooze") window.snooze(arg, [conv])
                else if (name === "compose") window.compose(arg)
                else if (name === "folder") commandBox.showFolders([conv])
                else if (name === "unsubscribe") window.askUnsubscribe()
                else if (name === "pin" || name === "unpin") window.pin([conv], name === "pin")
                else if (name === "mute" || name === "unmute") window.mute([conv], name === "mute")
                else if (name === "block") window.askBlock(mail)
                else if (name === "edit") window.editDraft(arg)
                else if (name === "answered") window.answered(arg)
                else window.act(name, null, [conv])
            }
            onSay: text => toast.show(text)
            onConvChanged: window.refreshOpen()
            snoozeTimes: () => window.laterTimes()
            starred: window.openRow ? window.openRow.flagged : parts.some(m => m.flagged)
            seen: window.openRow ? window.openRow.seen : parts.every(m => m.seen)
            pinned: window.openRow ? !!window.openRow.pinned : parts.some(m => m.pinned)
            muted: window.openRow ? !!window.openRow.muted : parts.some(m => m.muted)
            inTrash: ["trash", "spam"].includes(window.viewFolder?.role)
            inSpam: window.viewFolder?.role === "spam"
            account: window.ownerOf(mail)
            QQC2.SplitView.fillWidth: true
            QQC2.SplitView.minimumWidth: 320
        }
    }

    // ---- first run
    Kirigami.PlaceholderMessage {
        anchors.centerIn: parent
        width: Math.min(parent.width - 80, 460)
        visible: Mail.ready && window.accounts.length === 0
        icon.name: "mail-folder-inbox"
        text: qsTr("Add your email account")
        explanation: qsTr("You sign in once. Mail is kept on this PC, so it opens and searches instantly.")
        helpfulAction: Kirigami.Action {
            icon.name: "list-add"
            text: qsTr("Add account")
            onTriggered: signIn.show("")
        }
    }
    Kirigami.PlaceholderMessage {
        anchors.centerIn: parent
        width: Math.min(parent.width - 80, 460)
        visible: !Mail.ready && slowStart.done
        text: qsTr("Starting the mail service")
        Timer { id: slowStart; property bool done: false; interval: 1500; running: true; onTriggered: done = true }
    }

    CommandBox { id: commandBox; host: window }
    SettingsDialog { id: settings; host: window }
    FolderMenu { id: folderMenu; host: window }

    // ---- right-click on a conversation, or on several picked ones
    QQC2.Menu {
        id: rowMenu
        objectName: "rowMenu"
        property var mail: ({})
        readonly property string role: window.viewFolder?.role ?? ""
        // The whole selection when the click was on it, otherwise just this one.
        property var convs: []
        component Entry: QQC2.MenuItem { height: visible ? implicitHeight : 0 }
        function show(m, item, at) {
            mail = m
            convs = window.picked[m.conv] ? Object.keys(window.picked).map(Number) : [m.conv]
            popup(item, at.x, at.y)
        }
        Entry { visible: window.inOutbox; icon.name: "document-edit"; text: qsTr("Open"); onTriggered: window.openDraft(Mail.messages.indexOf(rowMenu.mail.conv)) }
        Entry { visible: !window.inOutbox; icon.name: "window-new"; text: qsTr("Open in new window"); onTriggered: window.popOut(rowMenu.mail) }
        Entry { visible: !window.inOutbox; icon.name: rowMenu.mail.seen ? "mail-mark-unread" : "mail-mark-read"; text: rowMenu.mail.seen ? qsTr("Mark as unread") : qsTr("Mark as read"); onTriggered: window.act(rowMenu.mail.seen ? "unread" : "read", null, rowMenu.convs) }
        Entry { visible: !window.inOutbox; icon.name: "starred-symbolic"; text: rowMenu.mail.flagged ? qsTr("Remove star") : qsTr("Star"); onTriggered: window.act(rowMenu.mail.flagged ? "unstar" : "star", null, rowMenu.convs) }
        Entry { visible: !window.inOutbox && !["archive", "all"].includes(rowMenu.role); icon.name: "archive-insert"; text: qsTr("Archive"); onTriggered: window.act("archive", null, rowMenu.convs) }
        Entry { visible: ["trash", "spam", "archive", "all"].includes(rowMenu.role); icon.name: "mail-folder-inbox"; text: qsTr("Move to Inbox"); onTriggered: window.act("inbox", null, rowMenu.convs) }
        Entry { visible: !window.inOutbox; icon.name: "folder"; text: qsTr("Move to folder…"); onTriggered: commandBox.showFolders(rowMenu.convs) }
        Entry { visible: !window.inOutbox; icon.name: "clock"; text: qsTr("Snooze…"); onTriggered: commandBox.showTimes(rowMenu.convs) }
        Entry { visible: !window.inOutbox; icon.name: "pin"; text: rowMenu.mail.pinned ? qsTr("Unpin") : qsTr("Pin to the top"); onTriggered: window.pin(rowMenu.convs, !rowMenu.mail.pinned) }
        Entry { visible: !window.inOutbox; icon.name: rowMenu.mail.muted ? "notifications" : "notifications-disabled"; text: rowMenu.mail.muted ? qsTr("Stop muting") : qsTr("Mute"); onTriggered: window.mute(rowMenu.convs, !rowMenu.mail.muted) }
        Entry { visible: !window.inOutbox && rowMenu.convs.length === 1 && rowMenu.role !== "sent"; icon.name: "im-ban-user"; text: qsTr("Block sender…"); onTriggered: window.askBlock(rowMenu.mail) }
        Entry { visible: !window.inOutbox && rowMenu.role !== "spam"; icon.name: "mail-mark-junk"; text: qsTr("Mark as spam"); onTriggered: window.act("spam", null, rowMenu.convs) }
        Entry { visible: rowMenu.role !== "trash"; icon.name: "edit-delete"; text: qsTr("Delete"); onTriggered: window.act("trash", null, rowMenu.convs) }
    }

    // What is being dragged, beside the pointer.
    Rectangle {
        objectName: "carried"
        visible: window.carried.length > 0
        z: 20
        x: Math.min(window.carriedAt.x + 14, window.width - width - 4)
        y: Math.min(window.carriedAt.y + 10, window.height - height - 4)
        width: load.implicitWidth + Kirigami.Units.largeSpacing * 2
        height: load.implicitHeight + Kirigami.Units.smallSpacing * 2
        radius: Kirigami.Units.cornerRadius
        color: Kirigami.Theme.backgroundColor
        border.color: window.canTake(window.dropFolder) ? Kirigami.Theme.highlightColor : Kirigami.Theme.disabledTextColor
        QQC2.Label {
            id: load
            anchors.centerIn: parent
            readonly property string what: window.carried.length === 1 ? qsTr("1 conversation") : qsTr("%1 conversations").arg(window.carried.length)
            text: window.canTake(window.dropFolder) ? qsTr("Move to %1").arg(window.dropFolder.name) : what
            textFormat: Text.PlainText
        }
    }

    // ---- what just happened, with a way back
    Rectangle {
        id: toast
        // What can still be undone, newest last. Each step runs out on its own.
        property var steps: []
        property bool offer: false
        property var action: null // something else to do, such as opening a saved draft
        function hold() { return 1000 * Math.max(4, Mail.settings.undoSeconds ?? 8) - 300 }
        function prune() { steps = steps.filter(s => s.until > Date.now()) }
        function present(text, undoable, time) {
            message.text = text
            offer = undoable
            action = null
            opacity = 1
            hideLater.interval = time
            hideLater.restart()
            message.Accessible.announce(text)
        }
        function show(text, undo, other) {
            prune()
            if (undo) steps = steps.concat([{text: text, run: undo, until: Date.now() + hold()}])
            present(text, !!undo, hold())
            action = other ?? null
        }
        function undo() {
            prune()
            if (steps.length === 0) { present(qsTr("Nothing left to undo"), false, 4000); return }
            const last = steps[steps.length - 1]
            steps = steps.slice(0, -1)
            last.run()
            const before = steps[steps.length - 1]
            if (before) present(qsTr("Undone. Before that: %1").arg(before.text), true, before.until - Date.now())
            else present(qsTr("Undone"), false, 2000)
        }
        objectName: "toast"
        // Below the message being read, so it never covers the list.
        readonly property bool beside: reader.visible && reader.width > 0
        readonly property real room: beside ? reader.width : parent.width
        anchors { bottom: parent.bottom; bottomMargin: Kirigami.Units.gridUnit }
        x: (beside ? parent.width - reader.width : 0) + Math.round((room - width) / 2)
        width: Math.min(content.implicitWidth + Kirigami.Units.gridUnit * 2, room - 24)
        height: content.implicitHeight + Kirigami.Units.largeSpacing * 2
        radius: Kirigami.Units.cornerRadius
        Kirigami.Theme.colorSet: Kirigami.Theme.Complementary
        Kirigami.Theme.inherit: false
        color: Kirigami.Theme.backgroundColor
        border.color: Kirigami.Theme.disabledTextColor
        opacity: 0
        visible: opacity > 0
        Behavior on opacity { NumberAnimation { duration: Kirigami.Units.shortDuration } }
        Timer { id: hideLater; onTriggered: toast.opacity = 0 }
        RowLayout {
            id: content
            anchors { fill: parent; leftMargin: Kirigami.Units.gridUnit; rightMargin: Kirigami.Units.gridUnit }
            QQC2.Label { id: message; Layout.fillWidth: true; textFormat: Text.PlainText; wrapMode: Text.Wrap; maximumLineCount: 3; elide: Text.ElideRight }
            QQC2.Button { visible: toast.offer; text: qsTr("Undo"); onClicked: toast.undo() }
            QQC2.Button { visible: !!toast.action; text: toast.action?.text ?? ""; onClicked: { const run = toast.action.run; toast.opacity = 0; run() } }
        }
    }

    SignIn { id: signIn; objectName: "signIn" }

    QQC2.Dialog {
        id: removal
        property var account: null
        anchors.centerIn: parent
        width: Math.min(window.width - 60, 420)
        modal: true
        title: qsTr("Remove %1?").arg(account?.email ?? "")
        standardButtons: QQC2.Dialog.Cancel
        QQC2.Label {
            width: parent.width
            wrapMode: Text.Wrap
            text: qsTr("This deletes the copy on this PC and its saved password. Nothing changes on the mail server.")
        }
        footer: QQC2.DialogButtonBox {
            QQC2.Button { text: qsTr("Remove"); icon.name: "edit-delete"; onClicked: { Mail.removeAccount(removal.account.id); removal.close() } }
            QQC2.Button { text: qsTr("Cancel"); onClicked: removal.close() }
        }
    }
}
