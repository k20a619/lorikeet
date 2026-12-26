import QtQuick
import QtQuick.Controls as QQC2
import org.kde.kirigami as Kirigami

// Recipients as separate names, with suggestions from people you already write to.
FocusScope {
    id: root
    property string label: ""
    property var people: [] // [{name, addr}]
    readonly property string text: people.map(show).concat(input.text.trim() ? [input.text.trim()] : []).join(", ")
    signal edited()
    property string problem: "" // shown right here, where it can be fixed
    onEdited: problem = ""
    property int chosen: -1 // picked with the arrow keys
    onPeopleChanged: chosen = -1
    // A long list is one short line until it's being changed. Addresses that need fixing always show.
    readonly property bool folded: !activeFocus && people.length > 5
    readonly property var shown: { const all = people.map((p, i) => i); return folded ? all.filter(i => i < 3 || !valid(people[i].addr)).slice(0, 6) : all }

    function check(needed) {
        commit()
        const bad = people.findIndex(p => !valid(p.addr))
        if (bad >= 0) { reveal(bad); problem = qsTr("\"%1\" isn't a complete email address. Press Enter to change it, or Delete to remove it.").arg(people[bad].addr); return false }
        if (needed && people.length === 0) { input.forceActiveFocus(); problem = needed; return false }
        return true
    }
    function reveal(i) {
        input.forceActiveFocus()
        chosen = i
        follow()
    }
    // Again once an unfolding list has been laid out.
    function follow() {
        const c = chosen >= 0 ? chips.itemAt(chosen) : null
        if (c && (c.y < flick.contentY || c.y + c.height > flick.contentY + flick.height)) flick.contentY = Math.max(0, Math.min(c.y, flick.contentHeight - flick.height))
    }
    function pick(i) { reveal(i); input.Accessible.announce(qsTr("%1, recipient %2 of %3").arg(people[i].name || people[i].addr).arg(i + 1).arg(people.length)) }
    onProblemChanged: if (problem) input.Accessible.announce(problem)

    implicitHeight: flick.height + (problem ? warning.implicitHeight + 4 : 0)
    implicitWidth: 200
    Accessible.name: label

    function show(p) { return p.name ? '"' + p.name.replace(/["\\]/g, "") + '" <' + p.addr + ">" : p.addr }
    function valid(addr) { return /^[^\s@<>",]+@([^\s@<>",]+\.[^\s@<>",.]+|localhost)$/.test(addr) }
    // Commas inside "Smith, Bob" <bob@example.com> don't separate people.
    function split(s) {
        const out = []
        let now = "", quoted = false
        for (const c of s) {
            if (c === '"') quoted = !quoted
            if (!quoted && (c === "," || c === ";" || c === "\n")) { out.push(now); now = "" } else now += c
        }
        return out.concat([now]).map(p => p.trim()).filter(p => p !== "").map(p => {
            const m = p.match(/^"?([^"<]*?)"?\s*<([^>]*)>$/)
            return m ? {name: m[1].trim(), addr: m[2].trim()} : {name: "", addr: p}
        })
    }
    function fill(s) { input.clear(); people = split(s) }
    function add(list) {
        const have = people.map(p => p.addr.toLowerCase())
        people = people.concat(list.filter(p => !have.includes(p.addr.toLowerCase())))
        input.clear()
        suggestions = []
        edited()
    }
    function commit() { if (input.text.trim()) add(split(input.text)) }
    function remove(i) { people = people.filter((p, n) => n !== i); edited(); input.forceActiveFocus() }
    function change(i) {
        const p = people[i]
        commit()
        people = people.filter(q => q !== p)
        input.text = show(p)
        input.forceActiveFocus()
        edited()
    }
    property var suggestions: []

    TapHandler { onTapped: input.forceActiveFocus() }
    HoverHandler { cursorShape: Qt.IBeamCursor }
    Flickable {
        id: flick
        width: parent.width
        height: Math.min(flow.implicitHeight, Kirigami.Units.gridUnit * 6)
        clip: contentHeight > height
        contentHeight: flow.implicitHeight
        interactive: contentHeight > height
        boundsBehavior: Flickable.StopAtBounds
        onContentHeightChanged: { if (root.chosen < 0) contentY = Math.max(0, contentHeight - height); else Qt.callLater(root.follow) }
        onHeightChanged: Qt.callLater(root.follow)
        QQC2.ScrollBar.vertical: QQC2.ScrollBar { visible: flick.interactive }
        Flow {
            id: flow
            width: flick.width
            spacing: Kirigami.Units.smallSpacing
            onPositioningComplete: { input.fit(); root.follow() }
            onWidthChanged: input.fit()
            Repeater {
                id: chips
                model: root.shown
                Rectangle {
                    id: chip
                    required property int modelData
                    readonly property var person: root.people[modelData] ?? {name: "", addr: ""}
                    readonly property bool ok: root.valid(person.addr)
                    readonly property bool picked: root.chosen === modelData
                    width: Math.min(flow.width, chipRow.implicitWidth + Kirigami.Units.largeSpacing + 2)
                    height: input.implicitHeight
                    radius: height / 2
                    readonly property color tone: ok ? Kirigami.Theme.highlightColor : Kirigami.Theme.negativeTextColor
                    color: Qt.alpha(tone, picked ? 0.45 : over.hovered ? 0.3 : 0.18)
                    border.width: picked ? 2 : ok ? 0 : 1
                    border.color: tone
                    HoverHandler { id: over; cursorShape: Qt.ArrowCursor }
                    TapHandler { onDoubleTapped: root.change(chip.modelData) }
                    QQC2.ToolTip.visible: over.hovered
                    QQC2.ToolTip.delay: Kirigami.Units.toolTipDelay
                    QQC2.ToolTip.text: ok ? person.addr : qsTr("%1 isn't a complete email address. Double-click to change it.").arg(person.addr)
                    Row {
                        id: chipRow
                        x: Kirigami.Units.largeSpacing
                        height: parent.height
                        QQC2.Label {
                            anchors.verticalCenter: parent.verticalCenter
                            width: Math.min(implicitWidth, flow.width - 60)
                            text: chip.person.name || chip.person.addr
                            textFormat: Text.PlainText
                            elide: Text.ElideRight
                        }
                        QQC2.AbstractButton {
                            width: height
                            height: parent.height
                            focusPolicy: Qt.NoFocus
                            onClicked: root.remove(chip.modelData)
                            Accessible.name: qsTr("Remove %1").arg(chip.person.name || chip.person.addr)
                            contentItem: Item {
                                Kirigami.Icon { anchors.centerIn: parent; width: 12; height: 12; source: "window-close"; opacity: parent.parent.hovered ? 1 : 0.7 }
                            }
                        }
                    }
                }
            }
            QQC2.Label {
                visible: root.folded && root.people.length > root.shown.length
                height: input.implicitHeight
                verticalAlignment: Text.AlignVCenter
                text: qsTr("and %1 more").arg(root.people.length - root.shown.length)
                opacity: 0.8
            }
            QQC2.TextField {
                id: input
                focus: true
                leftPadding: 0
                rightPadding: 0
                background: Item { implicitHeight: Math.round(Kirigami.Units.gridUnit * 1.5) }
                Accessible.name: root.label
                // Takes the rest of the line, or a line of its own.
                function fit() {
                    const last = chips.count ? chips.itemAt(chips.count - 1) : null
                    const left = last ? flow.width - last.x - last.width - flow.spacing - 1 : flow.width
                    width = !activeFocus ? Math.max(20, Math.min(left, 40)) : left < 140 ? flow.width : left
                }
                onTextEdited: {
                    root.chosen = -1
                    root.edited()
                    if (/[,;\n]/.test(text) && root.split(text + ",x").length > 1) { root.commit(); return }
                    if (text.endsWith(" ") && root.valid(text.trim())) { root.commit(); return }
                    const now = text.trim()
                    if (now === "") { root.suggestions = []; return }
                    Mail.call("contacts", {typed: now}, (rows, e) => {
                        if (now !== input.text.trim()) return
                        const have = root.people.map(p => p.addr.toLowerCase())
                        root.suggestions = e ? [] : rows.filter(r => !have.includes(r.addr.toLowerCase()))
                        menu.currentIndex = 0
                    })
                }
                onActiveFocusChanged: { if (!activeFocus) { root.suggestions = []; root.commit(); root.chosen = -1 } fit() }
                Keys.priority: Keys.BeforeItem
                Keys.onPressed: event => {
                    const enter = event.key === Qt.Key_Return || event.key === Qt.Key_Enter
                    if (event.modifiers & Qt.ControlModifier) return
                    event.accepted = true
                    if (popup.visible && event.key === Qt.Key_Down) menu.incrementCurrentIndex()
                    else if (popup.visible && event.key === Qt.Key_Up) menu.decrementCurrentIndex()
                    else if (popup.visible && (enter || event.key === Qt.Key_Tab)) root.add([root.suggestions[menu.currentIndex]])
                    else if (popup.visible && event.key === Qt.Key_Escape) root.suggestions = []
                    else if (root.chosen >= 0 && (event.key === Qt.Key_Backspace || event.key === Qt.Key_Delete)) root.remove(root.chosen)
                    else if (root.chosen >= 0 && enter) root.change(root.chosen)
                    else if (root.chosen >= 0 && event.key === Qt.Key_Right) { if (root.chosen < root.people.length - 1) root.pick(root.chosen + 1); else root.chosen = -1 }
                    else if (event.key === Qt.Key_Left && cursorPosition === 0 && root.people.length > 0) root.pick(Math.max(0, (root.chosen < 0 ? root.people.length : root.chosen) - 1))
                    else if (enter) root.commit()
                    else if (event.key === Qt.Key_Backspace && text === "" && root.people.length > 0) root.remove(root.people.length - 1)
                    else event.accepted = false
                }
                QQC2.Popup {
                    id: popup
                    popupType: QQC2.Popup.Item
                    y: input.height + 2
                    width: Math.min(root.width, 440)
                    padding: 1
                    visible: root.suggestions.length > 0
                    focus: false
                    contentItem: ListView {
                        id: menu
                        implicitHeight: contentHeight
                        model: root.suggestions
                        delegate: ListRow {
                            id: person
                            required property var modelData
                            required property int index
                            width: ListView.view.width
                            focusPolicy: Qt.NoFocus
                            highlighted: ListView.isCurrentItem
                            text: modelData.name ? modelData.name + "  " + modelData.addr : modelData.addr
                            onClicked: root.add([modelData])
                            contentItem: Row {
                                spacing: Kirigami.Units.largeSpacing
                                QQC2.Label { id: who; text: person.modelData.name; visible: text !== ""; textFormat: Text.PlainText; width: Math.min(implicitWidth, person.width / 2); elide: Text.ElideRight }
                                QQC2.Label { text: person.modelData.addr; textFormat: Text.PlainText; opacity: who.visible ? 0.75 : 1; width: person.width - (who.visible ? who.width : 0) - 40; elide: Text.ElideRight }
                            }
                        }
                    }
                }
            }
        }
    }
    Row {
        id: warning
        visible: root.problem !== ""
        anchors { top: flick.bottom; topMargin: 4 }
        spacing: Kirigami.Units.smallSpacing
        Kirigami.Icon { width: 16; height: 16; source: "data-error" }
        QQC2.Label { width: root.width - 24; text: root.problem; textFormat: Text.PlainText; wrapMode: Text.Wrap }
    }
}
