import QtQuick
import QtQuick.Controls as QQC2
import org.kde.kirigami as Kirigami

// The one main button of the window: send now, or open the times beside it.
Row {
    id: root
    property bool busy: false
    signal send()
    signal more(Item button)
    spacing: 1

    component Half: QQC2.AbstractButton {
        id: half
        enabled: !root.busy
        opacity: enabled ? 1 : 0.6
        height: Math.round(Kirigami.Units.gridUnit * 1.9)
        focusPolicy: Qt.TabFocus
        property bool first: true
        background: Rectangle {
            readonly property color base: Kirigami.Theme.highlightColor
            color: Qt.darker(base, half.down ? 1.8 : half.hovered ? 1.45 : 1.6) // dark enough for white text
            topLeftRadius: half.first ? 5 : 0
            bottomLeftRadius: half.first ? 5 : 0
            topRightRadius: half.first ? 0 : 5
            bottomRightRadius: half.first ? 0 : 5
            border.width: half.visualFocus ? 2 : 0
            border.color: Kirigami.Theme.textColor
        }
    }
    Half {
        objectName: "send"
        leftPadding: Kirigami.Units.gridUnit
        rightPadding: Kirigami.Units.gridUnit
        text: qsTr("Send")
        onClicked: root.send()
        QQC2.ToolTip.visible: hovered
        QQC2.ToolTip.delay: Kirigami.Units.toolTipDelay
        QQC2.ToolTip.text: qsTr("Send (Ctrl+Enter)")
        contentItem: Row {
            spacing: Kirigami.Units.smallSpacing * 1.5
            Kirigami.Icon { anchors.verticalCenter: parent.verticalCenter; width: 16; height: 16; source: "document-send-symbolic"; isMask: true; color: "white" }
            QQC2.Label { anchors.verticalCenter: parent.verticalCenter; text: qsTr("Send"); color: "white"; font.bold: true }
        }
    }
    Half {
        id: arrow
        first: false
        width: height
        text: qsTr("Send later")
        onClicked: root.more(arrow)
        QQC2.ToolTip.visible: hovered
        QQC2.ToolTip.delay: Kirigami.Units.toolTipDelay
        QQC2.ToolTip.text: text
        contentItem: Item { Kirigami.Icon { anchors.centerIn: parent; width: 16; height: 16; source: "arrow-down"; isMask: true; color: "white" } }
    }
}
