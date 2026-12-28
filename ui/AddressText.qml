import QtQuick
import QtQuick.Controls as QQC2
import org.kde.kirigami as Kirigami

// Names and addresses that can be selected, with a right click that copies the address under the pointer.
TextEdit {
    id: root
    property string address: "" // the one that was right-clicked

    function addressAt(x, y) {
        const found = []
        text.replace(/[^\s<>,;:"()]+@[^\s<>,;:"()]+/g, (m, index) => found.push({0: m, index: index})) // there is no matchAll here
        const at = positionAt(x, y)
        const hit = found.length === 1 ? found[0] : found.find(m => at >= m.index && at <= m.index + m[0].length)
        return hit ? hit[0] : ""
    }
    function copyAddress() {
        const from = text.indexOf(address)
        select(from, from + address.length)
        copy()
    }

    readOnly: true
    selectByMouse: true
    persistentSelection: menu.visible
    textFormat: TextEdit.PlainText
    wrapMode: TextEdit.Wrap
    font: Kirigami.Theme.defaultFont
    color: Kirigami.Theme.textColor
    selectionColor: Kirigami.Theme.highlightColor
    selectedTextColor: Kirigami.Theme.highlightedTextColor
    Accessible.role: Accessible.StaticText
    Accessible.name: text

    Keys.onPressed: event => {
        if (event.matches(StandardKey.Copy)) copy()
        else if (event.matches(StandardKey.SelectAll)) selectAll()
        else return
        event.accepted = true
    }
    // Otherwise Ctrl+A selects the messages in the list.
    Keys.onShortcutOverride: event => event.accepted = event.matches(StandardKey.Copy) || event.matches(StandardKey.SelectAll)
    HoverHandler { cursorShape: Qt.IBeamCursor }
    TapHandler {
        acceptedButtons: Qt.RightButton
        onPressedChanged: if (pressed) {
            root.address = root.addressAt(point.position.x, point.position.y)
            root.forceActiveFocus()
            menu.popup()
        }
    }
    QQC2.Menu {
        id: menu
        objectName: "addressMenu"
        QQC2.MenuItem {
            objectName: "copyAddress"
            visible: root.address !== ""
            height: visible ? implicitHeight : 0
            icon.name: "edit-copy"
            text: qsTr("Copy %1").arg(root.address.replace(/&/g, "&&"))
            onTriggered: root.copyAddress()
        }
        QQC2.MenuItem {
            icon.name: "edit-copy"
            text: qsTr("Copy selected text")
            enabled: root.selectedText !== ""
            onTriggered: root.copy()
        }
        QQC2.MenuItem { icon.name: "edit-select-all"; text: qsTr("Select all"); onTriggered: root.selectAll() }
    }
}
