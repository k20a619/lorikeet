import QtQuick
import QtQuick.Controls as QQC2
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

// The event in an invitation, with the answers to it.
Rectangle {
    id: root
    objectName: "inviteCard"
    property var mail: null
    property var invite: null
    property bool busy: false
    function offered() { return (mail?.files ?? []).some(f => /calendar|\/ics/i.test(f.mime) || /\.ics$/i.test(f.name)) }
    signal say(string text)
    signal answered(double draft, double due, var undo)

    onMailChanged: { invite = null; busy = false; if (offered()) load() }
    function load() {
        const id = mail.id
        Mail.call("invite", {message: id}, (r, e) => { if (!e && mail?.id === id) invite = r })
    }
    function answer(how) {
        const id = mail.id
        busy = true
        Mail.call("answer_invite", {message: id, answer: how}, (r, e) => {
            busy = false
            if (e) { say(e); return }
            if (mail?.id === id) load()
            answered(r.draftId, r.due, () => Mail.call("cancel_send", {draftId: r.draftId}, (x, e) => {
                if (e) { say(e); return }
                Mail.call("delete_draft", {draftId: r.draftId})
                Mail.call("answer_invite", {message: id, answer: ""}, () => { if (mail?.id === id) load() })
            }))
        })
    }
    function keep() {
        Mail.call("invite_file", {message: mail.id}, (r, e) => {
            if (e || !Mail.openFile(r.path)) say(e || qsTr("No calendar app was found to open it with."))
        })
    }
    function named(who) { return who ? who.name || who.addr : "" }
    readonly property string state_: {
        if (!invite) return ""
        if (invite.cancelled) return qsTr("This event was cancelled.")
        if (invite.method === "REPLY") {
            const g = invite.guests[0]
            const said = {ACCEPTED: qsTr("%1 is coming."), DECLINED: qsTr("%1 isn't coming."), TENTATIVE: qsTr("%1 might come.")}[g?.answer]
            return said ? said.arg(named(g)) : ""
        }
        return ({ACCEPTED: qsTr("You said yes."), DECLINED: qsTr("You said no."), TENTATIVE: qsTr("You said maybe.")})[invite.answered] ?? ""
    }

    visible: !!invite
    implicitHeight: card.implicitHeight + Kirigami.Units.largeSpacing * 2
    radius: Kirigami.Units.cornerRadius
    color: Kirigami.Theme.alternateBackgroundColor
    ColumnLayout {
        id: card
        anchors { left: parent.left; right: parent.right; top: parent.top; margins: Kirigami.Units.largeSpacing }
        spacing: Kirigami.Units.smallSpacing
        component Fact: Kirigami.SelectableLabel { Layout.fillWidth: true; visible: text !== ""; textFormat: Text.PlainText; wrapMode: Text.Wrap }
        Fact { text: root.invite?.title || qsTr("(no title)"); font.weight: Font.DemiBold }
        Fact { objectName: "inviteTime"; text: root.invite ? Mail.eventTime(root.invite) + (root.invite.repeats ? "  " + qsTr("(repeats)") : "") : "" }
        Fact { text: root.invite?.place ?? "" }
        Fact { text: root.invite?.organizer && root.invite.method !== "REPLY" ? qsTr("Organised by %1").arg(root.named(root.invite.organizer)) : ""; opacity: 0.7 }
        Fact { objectName: "inviteState"; text: root.state_ }
        Flow {
            Layout.fillWidth: true
            spacing: Kirigami.Units.smallSpacing
            visible: root.invite?.method !== "REPLY"
            component Answer: QQC2.Button {
                property string how
                visible: !!root.invite?.canAnswer && !root.invite.cancelled
                enabled: !root.busy
                checkable: true
                checked: root.invite?.answered === how
                onClicked: { root.answer(how); checked = Qt.binding(() => root.invite?.answered === how) }
            }
            Answer { objectName: "acceptInvite"; how: "ACCEPTED"; icon.name: "dialog-ok-apply"; text: qsTr("Yes") }
            Answer { how: "TENTATIVE"; icon.name: "question"; text: qsTr("Maybe") }
            Answer { how: "DECLINED"; icon.name: "dialog-cancel"; text: qsTr("No") }
            QQC2.Button { visible: !root.invite?.cancelled; icon.name: "view-calendar"; text: qsTr("Add to calendar"); onClicked: root.keep() }
        }
    }
}
