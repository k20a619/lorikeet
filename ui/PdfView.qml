import QtQuick
import QtQuick.Controls as QQC2
import QtQuick.Layouts
import QtQuick.Pdf
import org.kde.kirigami as Kirigami

// The pages of a PDF, as pictures only: links and scripts inside the file do nothing here.
ColumnLayout {
    id: root
    objectName: "pdfView"
    property real zoom: 1 // 1 fits the width
    readonly property bool ready: doc.status === PdfDocument.Ready
    readonly property int pages: ready ? doc.pageCount : 0
    readonly property int page: {
        const x = list.contentX + list.width / 2, y = list.contentY + list.height / 3, i = list.indexAt(x, y)
        return Math.max(0, i < 0 ? list.indexAt(x, y + list.spacing) : i) + 1 // between two pages there is none
    }
    property bool locked: false
    property bool tried: false
    function takeKeys() { (locked ? secret : list).forceActiveFocus() }
    function show(path) { doc.source = "file://" + path.split("/").map(encodeURIComponent).join("/") }
    function setZoom(z) {
        const at = list.contentHeight > 0 ? (list.contentY - list.originY) / list.contentHeight : 0
        zoom = Math.max(0.25, Math.min(4, z))
        list.forceLayout()
        list.contentY = list.originY + at * list.contentHeight
        list.returnToBounds()
    }
    spacing: Kirigami.Units.smallSpacing

    PdfDocument {
        id: doc
        onPasswordRequired: { root.locked = true; Qt.callLater(root.takeKeys) }
        onStatusChanged: if (doc.status === PdfDocument.Ready) { root.locked = false; Qt.callLater(root.takeKeys) }
    }
    RowLayout {
        visible: root.ready
        Layout.alignment: Qt.AlignHCenter
        QQC2.ToolButton { icon.name: "zoom-out"; text: qsTr("Zoom out"); display: QQC2.AbstractButton.IconOnly; onClicked: root.setZoom(root.zoom / 1.25) }
        QQC2.ToolButton { icon.name: "zoom-fit-width"; text: qsTr("Fit width"); display: QQC2.AbstractButton.IconOnly; onClicked: root.setZoom(1) }
        QQC2.ToolButton { icon.name: "zoom-in"; text: qsTr("Zoom in"); display: QQC2.AbstractButton.IconOnly; onClicked: root.setZoom(root.zoom * 1.25) }
        QQC2.Label { text: qsTr("Page %1 of %2").arg(root.page).arg(root.pages) }
    }
    ListView {
        id: list
        objectName: "pdfPages"
        readonly property real fit: Math.max(100, width - 2 * Kirigami.Units.gridUnit)
        visible: root.ready
        Layout.fillWidth: true
        Layout.fillHeight: true
        clip: true
        model: root.pages
        spacing: Kirigami.Units.largeSpacing
        contentWidth: Math.max(width, fit * root.zoom)
        flickableDirection: Flickable.AutoFlickIfNeeded
        boundsBehavior: Flickable.StopAtBounds
        QQC2.ScrollBar.vertical: QQC2.ScrollBar {}
        QQC2.ScrollBar.horizontal: QQC2.ScrollBar {}
        function by(d) { contentY = Math.max(originY, Math.min(originY + Math.max(0, contentHeight - height), contentY + d)) }
        Keys.onPressed: e => {
            const k = e.key, ctrl = e.modifiers & Qt.ControlModifier
            e.accepted = true
            if (k === Qt.Key_Down) by(60)
            else if (k === Qt.Key_Up) by(-60)
            else if (k === Qt.Key_PageDown || k === Qt.Key_Space) by(height * 0.9)
            else if (k === Qt.Key_PageUp) by(-height * 0.9)
            else if (k === Qt.Key_Home) positionViewAtBeginning()
            else if (k === Qt.Key_End) positionViewAtEnd()
            else if (ctrl && (k === Qt.Key_Plus || k === Qt.Key_Equal)) root.setZoom(root.zoom * 1.25)
            else if (ctrl && k === Qt.Key_Minus) root.setZoom(root.zoom / 1.25)
            else if (ctrl && k === Qt.Key_0) root.setZoom(1)
            else e.accepted = false
        }
        WheelHandler { acceptedModifiers: Qt.ControlModifier; onWheel: e => root.setZoom(root.zoom * (e.angleDelta.y > 0 ? 1.1 : 1 / 1.1)) }
        delegate: Item {
            id: sheet
            required property int index
            readonly property size points: doc.pagePointSize(index)
            width: list.contentWidth
            height: paper.height
            Rectangle {
                id: paper
                anchors.horizontalCenter: parent.horizontalCenter
                width: list.fit * root.zoom
                height: sheet.points.width > 0 ? width * sheet.points.height / sheet.points.width : width
                color: "white"
                PdfPageImage {
                    anchors.fill: parent
                    document: doc
                    currentFrame: sheet.index
                    asynchronous: true
                    // Sharp when zoomed in, without asking for a picture that fills the memory.
                    sourceSize.width: Math.min(4000, Math.round(paper.width * Screen.devicePixelRatio))
                    Accessible.name: qsTr("Page %1 of %2").arg(sheet.index + 1).arg(root.pages)
                }
            }
        }
    }
    ColumnLayout {
        visible: !root.ready && root.locked
        Layout.alignment: Qt.AlignCenter
        QQC2.Label { text: root.tried ? qsTr("That password didn't work. Try again.") : qsTr("This PDF needs a password.") }
        Kirigami.PasswordField {
            id: secret
            objectName: "pdfPassword"
            Layout.fillWidth: true
            Accessible.name: qsTr("Password")
            onAccepted: { root.tried = true; doc.password = text; text = "" }
        }
    }
    QQC2.Label {
        objectName: "pdfError"
        visible: doc.status === PdfDocument.Error && !root.locked
        Layout.alignment: Qt.AlignCenter
        text: qsTr("This PDF can't be shown here. Open it in another app instead.")
    }
}
