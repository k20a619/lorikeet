import QtQuick
import QtQuick.Controls as QQC2
import org.kde.kirigami as Kirigami

// Several lines of text. Tab moves on instead of being typed.
QQC2.TextArea {
    id: root
    property string label
    Accessible.name: label
    wrapMode: TextEdit.Wrap
    textFormat: TextEdit.PlainText
    Keys.onTabPressed: nextItemInFocusChain(true).forceActiveFocus(Qt.TabFocusReason)
    Keys.onBacktabPressed: nextItemInFocusChain(false).forceActiveFocus(Qt.BacktabFocusReason)
    Rectangle {
        anchors.fill: parent
        visible: !root.activeFocus
        color: "transparent"
        radius: Kirigami.Units.cornerRadius / 2
        opacity: root.enabled ? 1 : 0.5
        border.color: Kirigami.ColorUtils.linearInterpolation(Kirigami.Theme.backgroundColor, Kirigami.Theme.textColor, 0.5)
    }
}
