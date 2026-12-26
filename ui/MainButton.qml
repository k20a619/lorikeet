import QtQuick
import QtQuick.Controls as QQC2
import org.kde.kirigami as Kirigami

// The one main button of a window, in the same colours as Send.
QQC2.AbstractButton {
    id: root
    leftPadding: Kirigami.Units.gridUnit
    rightPadding: Kirigami.Units.gridUnit
    implicitWidth: label.implicitWidth + leftPadding + rightPadding
    implicitHeight: Math.round(Kirigami.Units.gridUnit * 1.7)
    focusPolicy: Qt.StrongFocus
    background: Rectangle {
        color: root.enabled ? Qt.darker(Kirigami.Theme.highlightColor, root.down ? 1.8 : root.hovered ? 1.45 : 1.6) // dark enough for white text
                            : Kirigami.ColorUtils.linearInterpolation(Kirigami.Theme.backgroundColor, Kirigami.Theme.textColor, 0.12)
        radius: Kirigami.Units.cornerRadius
        border.width: root.visualFocus ? 2 : 0
        border.color: Kirigami.Theme.textColor
    }
    contentItem: QQC2.Label {
        id: label
        horizontalAlignment: Text.AlignHCenter
        verticalAlignment: Text.AlignVCenter
        text: root.text
        color: root.enabled ? "white" : Kirigami.Theme.textColor
        opacity: root.enabled ? 1 : 0.7
        font.bold: true
    }
    Keys.onReturnPressed: click()
    Keys.onEnterPressed: click()
}
