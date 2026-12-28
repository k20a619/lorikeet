import QtQuick
import QtQuick.Controls as QQC2
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

// Right-click menus for folders and accounts. They live outside the folder list, because arriving
// mail rebuilds that list and would close a menu that belonged to it.
Item {
    id: root
    objectName: "folderMenu"
    property var host
    property var folder: ({})
    property var account: ({})
    readonly property bool busy: searchMenu.visible || menu.visible || accountMenu.visible || naming.visible || sure.visible
    // The mail service gives these folders a job, so they can't be renamed or deleted.
    readonly property bool own: folder.id > 0 && folder.role === ""
    readonly property string separator: account?.separator ?? ""
    readonly property string leaf: {
        const at = separator ? (folder.name ?? "").lastIndexOf(separator) : -1
        return (folder.name ?? "").slice(at + 1)
    }

    readonly property int place: Mail.accounts.findIndex(a => a.id === account.id)

    function accountOf(id) { return Mail.accounts.find(a => a.id === id) ?? {} }
    function showFolder(f, item, at) { folder = f; account = accountOf(f.account); menu.popup(item, at.x, at.y) }
    property var saved: ({}) // a saved search
    function showSearch(s, item, at) { saved = s; searchMenu.popup(item, at.x, at.y) }
    function nameSearch(query, name) { saved = {query: query}; naming.start("search", null, name ? qsTr("Rename %1").arg(name) : qsTr("Save this search"), name || query) }
    function showAccount(row, item, at) { account = accountOf(row.account); accountMenu.popup(item, at.x, at.y) }
    function create(accountId, parent) {
        account = accountOf(accountId)
        naming.start("create", parent, parent ? qsTr("New folder in %1").arg(parent.name) : qsTr("New folder"), "")
    }

    // A few are easy to put right by hand; thousands aren't, and this has no undo.
    function readAll(f) {
        if (f.unread <= 50) { host.readAll(f.id); return }
        sure.ask(qsTr("Mark %1 as read?").arg(f.name), qsTr("%1 unread messages will be marked as read on all your devices. This can't be undone.").arg(Number(f.unread).toLocaleString(Qt.locale(), "f", 0)),
                 qsTr("Mark as read"), () => host.readAll(f.id), "mail-mark-read")
    }

    function ask(heading, text, button, run, icon) { sure.ask(heading, text, button, run, icon) }

    component Entry: QQC2.MenuItem { height: visible ? implicitHeight : 0 }

    QQC2.Menu {
        id: menu
        objectName: "folderPopup"
        Entry { visible: root.folder.id >= -1; enabled: root.folder.unread > 0; icon.name: "mail-mark-read"; text: qsTr("Mark all as read"); onTriggered: root.readAll(root.folder) }
        Entry { icon.name: "view-refresh"; text: qsTr("Check for new mail"); onTriggered: root.host.checkMail() }
        Entry {
            visible: ["trash", "spam"].includes(root.folder.role)
            icon.name: "trash-empty"
            text: qsTr("Empty %1…").arg(root.folder.name ?? "")
            onTriggered: sure.ask(qsTr("Empty %1?").arg(root.folder.name),
                qsTr("Everything in it is deleted from the mail server for good, on all your devices. You have a few seconds to undo."),
                qsTr("Empty"), () => root.host.emptyFolder(root.folder))
        }
        Entry { visible: root.folder.id > 0; icon.name: "folder-new"; text: qsTr("New folder…"); onTriggered: root.create(root.folder.account, null) }
        Entry { visible: root.own && root.separator !== ""; icon.name: "folder-new"; text: qsTr("New folder inside…"); onTriggered: root.create(root.folder.account, root.folder) }
        Entry { visible: root.folder.id > 0 && !["starred", "important", "all"].includes(root.folder.role); icon.name: "document-import"; text: qsTr("Import messages…"); onTriggered: root.host.importMail(root.folder) }
        Entry { visible: root.own; icon.name: "edit-rename"; text: qsTr("Rename…"); onTriggered: naming.start("rename", root.folder, qsTr("Rename %1").arg(root.folder.name), root.leaf) }
        Entry { visible: root.folder.id > 0 && root.folder.role !== "inbox"; icon.name: "view-hidden"; text: qsTr("Hide"); onTriggered: root.host.hideFolder(root.folder, true) }
        Entry {
            visible: root.own
            icon.name: "edit-delete"
            text: qsTr("Delete…")
            onTriggered: sure.ask(qsTr("Delete %1?").arg(root.folder.name),
                root.account.kind === "gmail" ? qsTr("Gmail removes the label from its mail. The messages themselves stay in All mail.")
                                              : qsTr("The mail inside moves to Trash first. The folder disappears on all your devices."),
                qsTr("Delete"), () => root.host.changeFolder("delete", {account: root.folder.account, folder: root.folder.id}, qsTr("Folder deleted")))
        }
    }
    QQC2.Menu {
        id: searchMenu
        objectName: "searchPopup"
        QQC2.MenuItem { icon.name: "edit-rename"; text: qsTr("Rename…"); onTriggered: root.nameSearch(root.saved.query, root.saved.name) }
        QQC2.MenuItem { icon.name: "edit-delete"; text: qsTr("Remove"); onTriggered: root.host.removeSearch(root.saved.query) }
    }
    QQC2.Menu {
        id: accountMenu
        objectName: "accountPopup"
        QQC2.MenuItem { icon.name: "folder-new"; text: qsTr("New folder…"); onTriggered: root.create(root.account.id, null) }
        QQC2.MenuItem { icon.name: "view-refresh"; text: qsTr("Check for new mail"); onTriggered: root.host.checkMail() }
        Entry { visible: Mail.accounts.length > 1; enabled: root.place > 0; icon.name: "go-up"; text: qsTr("Move up"); onTriggered: root.host.placeAccount(root.account.id, root.place - 1) }
        Entry { visible: Mail.accounts.length > 1; enabled: root.place < Mail.accounts.length - 1; icon.name: "go-down"; text: qsTr("Move down"); onTriggered: root.host.placeAccount(root.account.id, root.place + 1) }
        QQC2.MenuItem { icon.name: "configure"; text: qsTr("Account settings"); onTriggered: root.host.openSettings("accounts", root.account.id) }
        QQC2.MenuItem { icon.name: "unlock"; text: qsTr("Sign in again"); onTriggered: root.host.signInAgain(root.account.email) }
        QQC2.MenuItem { icon.name: "edit-delete"; text: qsTr("Remove from this PC…"); onTriggered: root.host.askRemoval(root.account) }
    }

    QQC2.Dialog {
        id: naming
        objectName: "folderName"
        property string what
        property var target
        function start(kind, folder, heading, text) { what = kind; target = folder; title = heading; name.text = text; open(); name.forceActiveFocus(); name.selectAll() }
        function done() {
            const text = name.text.trim()
            if (!text) return
            close()
            if (what === "search") { root.host.saveSearch(text, root.saved.query); return }
            root.host.changeFolder(what, {account: root.account.id, folder: target?.id ?? null, name: text},
                                   what === "create" ? qsTr("%1 created").arg(text) : qsTr("Renamed to %1").arg(text))
        }
        parent: QQC2.Overlay.overlay
        anchors.centerIn: parent
        width: Math.min(parent.width - 60, 380)
        modal: true
        QQC2.TextField { id: name; objectName: "folderNameField"; width: parent.width; maximumLength: 100; placeholderText: naming.what === "search" ? qsTr("Name") : qsTr("Folder name"); onAccepted: naming.done() }
        footer: QQC2.DialogButtonBox {
            QQC2.Button { text: naming.what === "create" ? qsTr("Create") : naming.what === "search" ? qsTr("Save") : qsTr("Rename"); enabled: name.text.trim() !== ""; onClicked: naming.done() }
            QQC2.Button { text: qsTr("Cancel"); onClicked: naming.close() }
        }
    }
    QQC2.Dialog {
        id: sure
        objectName: "folderSure"
        property var action
        property string verb
        property string look
        function ask(heading, text, button, run, icon) { look = icon ?? "edit-delete"; title = heading; why.text = text; verb = button; action = run; open() }
        function go() { close(); action() }
        parent: QQC2.Overlay.overlay
        anchors.centerIn: parent
        width: Math.min(parent.width - 60, 420)
        modal: true
        QQC2.Label { id: why; width: parent.width; wrapMode: Text.Wrap }
        footer: QQC2.DialogButtonBox {
            QQC2.Button { text: sure.verb; icon.name: sure.look; onClicked: sure.go() }
            QQC2.Button { text: qsTr("Cancel"); onClicked: sure.close() }
        }
    }
}
