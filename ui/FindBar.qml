import QtQuick
import QtQuick.Controls as QQC2
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

// Finds words in the open message, whether it is a web page or plain text.
RowLayout {
    id: root
    objectName: "findBar"
    property var sheet: null // the page, for formatted mail
    property var plain: null // the text box, for plain mail
    property Item next: null // gets the keyboard back; a hidden box would go on swallowing keys
    property int count: 0
    property int at: 0
    readonly property bool typing: visible && box.activeFocus
    signal reveal(int position)
    visible: false

    function start() { visible = true; box.forceActiveFocus(); box.selectAll(); look(0) }
    function stop() {
        if (!visible) return
        if (box.activeFocus) next?.forceActiveFocus()
        visible = false
        pause.stop()
        count = 0
        if (sheet) sheet.findText("")
        plain?.deselect()
    }
    // "by" is 0 for the first match, 1 for the next and -1 for the one before.
    function look(by) {
        const want = box.text
        if (sheet) {
            if (want === "") count = 0
            sheet.findText(want, by < 0 ? 1 : 0) // 1 is backwards
            return
        }
        const text = (plain?.getText(0, plain.length) ?? "").toLowerCase(), low = want.toLowerCase(), all = []
        if (low !== "") for (let i = text.indexOf(low); i >= 0; i = text.indexOf(low, i + low.length)) all.push(i)
        count = all.length
        if (count === 0) { plain?.deselect(); return }
        at = by === 0 ? 1 : (at - 1 + by + count) % count + 1
        plain.select(all[at - 1], all[at - 1] + low.length)
        reveal(all[at - 1])
    }
    // The bar takes room from the text, which may push the match out of sight.
    function again() { if (visible && plain && count > 0) reveal(plain.selectionStart) }
    Connections {
        target: root.sheet
        function onFindTextFinished(result) { root.count = result.numberOfMatches; root.at = result.activeMatch }
        // A page still loading has nothing to find yet.
        function onLoadingChanged(info) {
            if (info.status !== 2 || !root.visible || box.text === "") return
            root.sheet.findText("") // or the same words would only continue the search of the page before
            root.look(0)
        }
    }

    // Searches that overlap can lose the last one, so fast typing is searched for once.
    Timer { id: pause; interval: 120; onTriggered: root.look(0) }
    QQC2.TextField {
        id: box
        objectName: "findText"
        Layout.fillWidth: true
        placeholderText: qsTr("Find in this message")
        Accessible.name: placeholderText
        onTextEdited: pause.restart()
        onAccepted: { const fresh = pause.running; pause.stop(); root.look(fresh ? 0 : 1) }
        Keys.onPressed: event => {
            if (event.key === Qt.Key_Escape) root.stop()
            else if (event.key === Qt.Key_F && event.modifiers === Qt.ControlModifier) box.selectAll()
            else if ((event.key === Qt.Key_Return || event.key === Qt.Key_Enter) && event.modifiers & Qt.ShiftModifier) root.look(-1)
            else return
            event.accepted = true
        }
    }
    QQC2.Label {
        text: box.text === "" ? "" : root.count === 0 ? qsTr("Not found") : qsTr("%1 of %2").arg(root.at).arg(root.count)
        opacity: 0.7
    }
    component Step: QQC2.ToolButton { display: QQC2.AbstractButton.IconOnly; QQC2.ToolTip.visible: hovered; QQC2.ToolTip.text: text }
    Step { icon.name: "go-up"; text: qsTr("Previous match (Shift+Enter)"); enabled: root.count > 0; onClicked: root.look(-1) }
    Step { icon.name: "go-down"; text: qsTr("Next match (Enter)"); enabled: root.count > 0; onClicked: root.look(1) }
    Step { icon.name: "dialog-close"; text: qsTr("Close (Esc)"); onClicked: root.stop() }
}
