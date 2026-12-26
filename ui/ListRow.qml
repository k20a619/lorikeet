import QtQuick
import QtQuick.Controls as QQC2
import org.kde.kirigami as Kirigami

// A list row whose selection is a tint of the highlight colour, so its text keeps the normal
// colours and stays readable. The style's solid highlight gives white text only 2.4:1 in Breeze.
QQC2.ItemDelegate {
    id: control
    property bool outlined: visualFocus
    background: Rectangle {
        radius: Kirigami.Units.cornerRadius
        color: Kirigami.ColorUtils.tintWithAlpha(Kirigami.Theme.backgroundColor, Kirigami.Theme.highlightColor,
                                                 control.highlighted || control.down ? 0.3 : control.hovered ? 0.12 : 0)
        border.width: control.outlined ? 1 : 0
        border.color: Kirigami.Theme.highlightColor
    }
}
