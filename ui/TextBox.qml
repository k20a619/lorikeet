import QtQuick
import QtQuick.Controls as QQC2
import org.kde.kirigami as Kirigami

// A text box with a spoken name, and an outline that stays visible in every KDE style.
QQC2.TextField {
    property string label
    property bool outlined: true
    Accessible.name: label
    Rectangle {
        anchors.fill: parent
        visible: parent.outlined && !parent.activeFocus
        color: "transparent"
        radius: Kirigami.Units.cornerRadius / 2
        opacity: parent.enabled ? 1 : 0.5
        border.color: Kirigami.ColorUtils.linearInterpolation(Kirigami.Theme.backgroundColor, Kirigami.Theme.textColor, 0.5)
    }
}
