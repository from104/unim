/**
 * UNIM Qt5 Input Context 구현
 *
 * DBus를 통해 unim-daemon과 통신합니다.
 */

#include "input_context.hpp"
#include "unim_dbus_client.hpp"
#include "unim_surrounding_word_qt.hpp"

#include <QCoreApplication>
#include <QPointer>
#include <QGuiApplication>
#include <QInputMethodEvent>
#include <QKeyEvent>
#include <QTextCharFormat>
#include <QWidget>
#include <QDBusConnection>
#include <QDBusMessage>
#include <QDebug>
#include <QStandardPaths>
#include <QDir>
#include <QDateTime>
#include <QFile>
#include <QTextStream>
#include <cstdlib>
#include <cstring>
#include <algorithm>
#include <unistd.h>

/* 디버그 로깅 시스템 */
static bool unim_debug_enabled = false;
static bool unim_debug_checked = false;

static QString unimLogSanitize(const QString &raw)
{
    QString out;
    out.reserve(raw.size());
    for (int i = 0; i < raw.size(); ++i) {
        QChar c = raw.at(i);
        ushort u = c.unicode();
        const bool ok = (u >= 'A' && u <= 'Z') || (u >= 'a' && u <= 'z')
                     || (u >= '0' && u <= '9') || u == '-' || u == '_';
        out.append(ok ? c : QChar('-'));
    }
    return out;
}

static QString unimLogProcessName()
{
    QFile f(QStringLiteral("/proc/self/comm"));
    if (f.open(QIODevice::ReadOnly | QIODevice::Text)) {
        QByteArray data = f.readAll().trimmed();
        f.close();
        if (!data.isEmpty()) {
            QString s = unimLogSanitize(QString::fromLocal8Bit(data));
            if (!s.isEmpty()) return s;
        }
    }
    return QStringLiteral("unknown");
}

/* 윈도우 세션·앱(프로세스)별 로그 파일 경로:
 *   ~/.unim-log/{session-tag}_{YYYY-MM-DD}_{progname}-{pid}.log
 *   session-tag 우선순위: XDG_SESSION_ID > WAYLAND_DISPLAY > DISPLAY.
 *   progname/pid 는 호스트 프로세스 (Qt IM 모듈은 호스트 앱 안에서 동작).
 */
static QString unimLogPath()
{
    QString home = QStandardPaths::writableLocation(QStandardPaths::HomeLocation);
    QString dir = home + "/.unim-log";
    QDir().mkpath(dir);

    QByteArray xdg = qgetenv("XDG_SESSION_ID");
    QByteArray wl = qgetenv("WAYLAND_DISPLAY");
    QByteArray x11 = qgetenv("DISPLAY");
    QString rawTag;
    if (!xdg.isEmpty()) rawTag = QStringLiteral("xdg-") + QString::fromLocal8Bit(xdg);
    else if (!wl.isEmpty()) rawTag = QStringLiteral("wl-") + QString::fromLocal8Bit(wl);
    else if (!x11.isEmpty()) rawTag = QStringLiteral("x11-") + QString::fromLocal8Bit(x11);
    else rawTag = QStringLiteral("unknown");

    const QString tag = unimLogSanitize(rawTag);
    const QString date = QDateTime::currentDateTime().toString("yyyy-MM-dd");
    const QString progname = unimLogProcessName();
    const long long pid = static_cast<long long>(getpid());

    return dir + "/" + tag + "_" + date + "_" + progname + "-" + QString::number(pid) + ".log";
}

/* 중앙 로깅 함수 - 콘솔과 파일에 동시 출력 */
static void unim_log_message(const char *module, const QString &message)
{
    if (!unim_debug_enabled) return;

    QString timestamp = QDateTime::currentDateTime().toString("yyyy/MM/dd hh:mm:ss");
    QString logLine = QString("[%1] - [%2] - %3").arg(timestamp, module, message);

    /* 콘솔 출력 */
    qDebug().noquote() << logLine;

    /* 파일 출력 */
    QString logPath = unimLogPath();
    QFile file(logPath);
    if (file.open(QIODevice::Append | QIODevice::Text)) {
        QTextStream out(&file);
        out << logLine << "\n";
        file.close();
    }
}

#define UNIM_DEBUG(...) \
    unim_log_message("QT5_IM", QString(__VA_ARGS__))

static void unim_check_debug_env()
{
    if (!unim_debug_checked) {
        const char *env = std::getenv("UNIM_DEVELOP");
        if (env && std::strcmp(env, "1") == 0) {
            unim_debug_enabled = true;
            unim_log_message("QT5_IM", "디버그 모드 활성화 (UNIM_DEVELOP=1)");
        }
        unim_debug_checked = true;
    }
}

/* 입력 필드 목적(purpose) 판정: Qt::InputMethodHints → UNIM ContentPurpose.
 * setFocusObject()(포커스 진입 시)와 update(Qt::ImHints)(포커스 유지 중 힌트 변경 시)
 * 양쪽이 이 함수를 공유해야 판정 로직이 갈리지 않는다.
 * ImhHiddenText → Password 만 차단한다. ImhSensitiveData 는 제외 —
 * 카드번호 등 "보이는" 민감 필드에도 설정되며, Password purpose 는 한글 조합 차단 +
 * 영문 강제까지 걸어 이런 필드에서 "한글이 안 쳐짐" 회귀를 만든다. */
static quint32 purposeFromHints(Qt::InputMethodHints hints)
{
    quint32 purpose = 0; /* Normal */
    if (hints & Qt::ImhHiddenText) {
        purpose = 1; /* Password */
    } else if (hints & Qt::ImhDigitsOnly) {
        purpose = 4; /* Number */
    } else if (hints & Qt::ImhUrlCharactersOnly) {
        purpose = 5; /* Url */
    } else if (hints & Qt::ImhEmailCharactersOnly) {
        purpose = 3; /* Email */
    }
    return purpose;
}


/* 커서 앞 `codepoints` 개 코드포인트가 차지하는 UTF-16 단위 수. 데몬의 지울 글자 수는
 * 코드포인트 기준인데 QInputMethodEvent 의 교체 범위는 UTF-16 단위다 — BMP 밖 글자(이모지)
 * 가 섞이면 덜 지운다. surrounding 을 못 읽으면 받은 값을 그대로 쓴다. */
static int unim_utf16_units_before_cursor(QObject *focusObj, quint32 codepoints)
{
    QInputMethodQueryEvent q(Qt::ImSurroundingText | Qt::ImCursorPosition);
    QCoreApplication::sendEvent(focusObj, &q);
    const QString text = q.value(Qt::ImSurroundingText).toString();
    const int cur = q.value(Qt::ImCursorPosition).toInt();
    if (text.isEmpty() || cur <= 0 || cur > text.size())
        return (int)codepoints;
    int i = cur;
    quint32 n = 0;
    while (i > 0 && n < codepoints) {
        --i;
        if (i > 0 && text.at(i).isLowSurrogate() && text.at(i - 1).isHighSurrogate())
            --i;
        ++n;
    }
    if (n < codepoints)
        return (int)codepoints;
    return cur - i;
}

UnimInputContext::UnimInputContext()
    : m_dbus(nullptr)
    , m_focusObject(nullptr)
    , m_composing(false)
    , m_popupActive(false)
{
    unim_check_debug_env();
    UNIM_DEBUG("UnimInputContext 생성 시작");
    
    // 창 식별자 생성 (컨텍스트 포인터 기반)
    m_windowId = QString::asprintf("qt5-ctx-%p", static_cast<void*>(this));
    
    m_dbus = new UnimDbusClient(QStringLiteral("qt5-unim"), m_windowId);
    m_surrounding = std::make_unique<UnimSurroundingWordQt>(
        m_dbus, &m_contentPurpose,
        [](const QString &msg) { UNIM_DEBUG(msg); });

    if (m_dbus && m_dbus->isValid()) {
        UNIM_DEBUG(QString::asprintf("UnimInputContext 생성 완료 (window_id: %s)", qPrintable(m_windowId)));
        // AutoTypeFix 시그널 콜백 등록
        m_dbus->setAutoTypeFixCallback([this](quint32 deleteChars, const QString &commitText, const QString &preeditText) {
            // 교체 글(오타 교정·한자·상용구 내용)은 로그에 남기지 않는다 — 글자 수만.
            UNIM_DEBUG(QString::asprintf("AutoTypeFix: delete=%u, commit=%d자, preedit=%d자",
                       deleteChars, (int)commitText.size(), (int)preeditText.size()));
            QObject *focusObj = QGuiApplication::focusObject();
            if (!focusObj) return;
            // 교체 신호가 도착하기 전에 포커스가 다른 위젯으로 옮겨졌거나 민감 칸이 되었으면
            // 적용하지 않는다(새 위젯의 글자를 지우거나 비밀번호 칸에 쓰지 않는다).
            if (focusObj != m_focusObject || unim_is_sensitive(m_contentPurpose)) {
                UNIM_DEBUG("AutoTypeFix: 포커스 불일치 또는 민감 칸 — 적용 안 함");
                return;
            }

            // 키패드 자판의 숫자패드 '-': 앱에 Backspace 글쇠를 보낸다(선택 영역도 지워진다).
            if (deleteChars == 1 && commitText.isEmpty() && preeditText.isEmpty()) {
                QKeyEvent press(QEvent::KeyPress, Qt::Key_Backspace, Qt::NoModifier, QStringLiteral("\b"));
                QCoreApplication::sendEvent(focusObj, &press);
                QKeyEvent release(QEvent::KeyRelease, Qt::Key_Backspace, Qt::NoModifier, QStringLiteral("\b"));
                QCoreApplication::sendEvent(focusObj, &release);
                return;
            }

            // [KONSOLE-DIAG] 진단: focusObject 클래스명 확인
            const char *className = focusObj->metaObject()->className();
            UNIM_DEBUG(QString::asprintf("AutoTypeFix focus class: %s",
                       className ? className : "(null)"));
            const bool isTerminalDisplay =
                className && std::strstr(className, "TerminalDisplay") != nullptr;

            // 1. 기존 텍스트 삭제 + commit 텍스트 적용
            {
                QInputMethodEvent ev;
                if (isTerminalDisplay) {
                    // [KONSOLE-DIAG] Konsole 은 replacementStart/Length 무시 →
                    // commit string 에 \b 직접 포함하는 워크어라운드 검증
                    QString prefixed = QString((int)deleteChars, QChar(0x08)) + commitText;
                    ev.setCommitString(prefixed);
                    UNIM_DEBUG(QString::asprintf(
                        "AutoTypeFix konsole-mode: \\b*%u + %d자",
                        deleteChars, (int)commitText.size()));
                } else {
                    const int units = unim_utf16_units_before_cursor(focusObj, deleteChars);
                    ev.setCommitString(commitText, -units, units);
                }
                QCoreApplication::sendEvent(focusObj, &ev);
            }

            // 2. preedit 설정 (순방향: 마지막 음절을 조합 상태로)
            if (!preeditText.isEmpty()) {
                QList<QInputMethodEvent::Attribute> attrs;
                QTextCharFormat fmt;
                fmt.setUnderlineStyle(QTextCharFormat::SingleUnderline);
                attrs << QInputMethodEvent::Attribute(
                    QInputMethodEvent::TextFormat, 0, preeditText.length(), fmt);
                QInputMethodEvent ev(preeditText, attrs);
                QCoreApplication::sendEvent(focusObj, &ev);
                m_composing = true;
            } else {
                m_composing = false;
            }
            // 직후 reset()/commit() 이 이 preedit 을 확정하도록 클라이언트 캐시를 맞춘다.
            m_dbus->setPreeditCache(preeditText);
        });
        // ReplaceSurroundingText 시그널 콜백 등록 (대상③, v1.6) — qt-common 으로 위임
        m_surrounding->installReplaceSurroundingCallback();
        // CommitText 시그널 콜백 등록 (Standalone 팝업 마우스 클릭 커밋)
        m_dbus->setCommitTextCallback([this](const QString &text) {
            UNIM_DEBUG(QString::asprintf("CommitText: %s", qPrintable(unim_mask(m_contentPurpose, text))));
            QObject *focusObj = QGuiApplication::focusObject();
            if (!focusObj) return;
            QInputMethodEvent ev;
            ev.setCommitString(text);
            QCoreApplication::sendEvent(focusObj, &ev);
        });
        /* Standalone popup 시그널 핸들러 — m_popupActive 플래그 관리용 */
        m_dbus->setShowEmojiPopupCallback(
            [this](const QString &,
                   const QStringList &,
                   const QString &,
                   const QStringList &,
                   const QList<UnimDbusClient::EmojiCategoryInfo> &,
                   qint32, qint32, qint32, qint32) {
                /* Standalone: unim-gui-gtk 가 팝업 전담. 플래그만 세운다. */
                m_popupActive = true;
            });
        m_dbus->setHidePopupCallback([this]() {
            m_popupActive = false;
        });
    } else {
        UNIM_DEBUG("UnimInputContext 생성 (DBus 연결 실패)");
    }

}

UnimInputContext::~UnimInputContext()
{
    delete m_dbus;
    m_dbus = nullptr;
}

bool UnimInputContext::isValid() const
{
    return m_dbus != nullptr && m_dbus->isValid();
}

void UnimInputContext::reset()
{
    /* 조합 중인 글자를 먼저 커밋 */
    if (m_dbus) {
        QString commit = m_dbus->reset();
        if (!commit.isEmpty()) {
            commitString(commit);
        }
        m_composing = false;
        updatePreedit();
    }

}

void UnimInputContext::commit()
{
    /* 조합 중인 글자를 먼저 커밋 */
    if (m_dbus && m_composing) {
        QString commit = m_dbus->reset();
        if (!commit.isEmpty()) {
            commitString(commit);
        }
        m_composing = false;
        updatePreedit();
    }
}

void UnimInputContext::update(Qt::InputMethodQueries queries)
{
    if (queries & Qt::ImCursorRectangle) {
        if (m_focusObject) {
            QInputMethodQueryEvent query(Qt::ImCursorRectangle);
            QCoreApplication::sendEvent(m_focusObject, &query);
            QRect rect = query.value(Qt::ImCursorRectangle).toRect();
            if (rect.isValid()) {
                /* 위젯의 글로벌 좌표로 변환 */
                QObject *window = m_focusObject;
                while (window) {
                    if (auto *w = qobject_cast<QWidget*>(window)) {
                        QPoint globalPos = w->mapToGlobal(rect.topLeft());
                        m_cursorRect = QRect(globalPos, rect.size());
                        break;
                    }
                    window = window->parent();
                }

                /* 커서 위치를 데몬에 보고 (팝업 포지셔닝용) */
                if (m_dbus && m_cursorRect.isValid()) {
                    m_dbus->reportCursorRect(
                        m_cursorRect.x(), m_cursorRect.y(),
                        m_cursorRect.width(), m_cursorRect.height());
                }
            }
        }
    }

    if (queries & Qt::ImHints) {
        /* mid-focus 힌트 변경 반영 (예: QLineEdit::setEchoMode 런타임 전환).
         * setFocusObject() 는 새 포커스 진입 시 1회만 불리므로, 같은 위젯에 포커스가
         * 유지된 채 힌트만 바뀌는 경우(비번 표시 토글 등)는 여기서 따로 잡아야 한다.
         * update() 는 커서 이동 등으로도 자주 호출되므로 m_contentPurpose 캐시와
         * 비교해 값이 실제로 바뀐 경우에만 송신한다(risk: 미대응 시 필드 전환당
         * 수십 회 SetContentType 스팸). */
        if (m_focusObject && m_dbus) {
            QInputMethodQueryEvent hintsQuery(Qt::ImHints);
            QCoreApplication::sendEvent(m_focusObject, &hintsQuery);
            Qt::InputMethodHints hints = static_cast<Qt::InputMethodHints>(
                hintsQuery.value(Qt::ImHints).toInt());
            quint32 purpose = purposeFromHints(hints);
            if (purpose != m_contentPurpose) {
                m_contentPurpose = purpose;
                m_dbus->setContentType(purpose);
                UNIM_DEBUG(QString::asprintf("content_type 갱신(mid-focus): hints=0x%x, purpose=%u",
                           static_cast<int>(hints), purpose));
            }
        }
    }

    if (queries & (Qt::ImSurroundingText | Qt::ImCursorPosition | Qt::ImAnchorPosition)) {
        /* 한자 단어 대상②(선택 영역) 재질의 — HANJA_WORD_SPEC.md §2.10/§4.5.
         * focus-in 1회 스냅샷(setFocusObject)만으로는 같은 위젯에 포커스가 유지된 채
         * 선택이 바뀌는 경우(예: QLineEdit Tab 포커스=전체 선택 스냅샷이 이후 타이핑으로
         * stale 화)를 못 잡는다. update() 는 커서·선택 변경 시마다 불리므로 여기서 캐시와
         * 비교해 값이 실제로 바뀐 경우에만 DBus 로 보낸다(설정된 커스텀 hanja_keys 포함 —
         * F9/Hangul_Hanja 하드코딩 pull 경로(아래 filterEvent 의 Key_F9 분기)에는
         * 별도 재질의를 두지 않는다, HANJA_WORD_SPEC.md §4.5 "중복" 참고). */
        m_surrounding->push(m_focusObject, false);
    }
}

void UnimInputContext::invokeAction(QInputMethod::Action action, int cursorPosition)
{
    Q_UNUSED(action);
    Q_UNUSED(cursorPosition);
}

bool UnimInputContext::filterEvent(const QEvent *event)
{
    if (!m_dbus || !m_dbus->isValid() || !m_focusObject) {
        UNIM_DEBUG("filterEvent: DBus/포커스 없음, 키 무시");
        return false;
    }

    if (event->type() != QEvent::KeyPress) {
        return false;
    }

    /* 포커스 위젯이 입력기를 받지 않으면(ImEnabled=false: 글자 칸이 아닌 곳) 키는 앱이
     * 그대로 받는다. Slint 는 TextInput 밖에서 WA_InputMethodEnabled 를 끈다. 이 검사가
     * 없으면 한글 모드에서 글자 단축키(Glasslet Day 의 T·D·W 등)가 조합·커밋으로 먹힌다.
     * ibus Qt 모듈과 같은 규칙. */
    if (!inputMethodAccepted()) {
        UNIM_DEBUG("filterEvent: 입력기를 받지 않는 위젯, 키 통과");
        return false;
    }

    const QKeyEvent *keyEvent = static_cast<const QKeyEvent *>(event);

    /* 수정자 키만 눌린 경우 바이패스 (preedit에 영향 없이 앱으로 전달) */
    int key = keyEvent->key();
    /* bare Alt_R(evdev 100)은 스킵하지 않는다 — 토글 여부는 데몬 toggle_keys 가 판정(§3.4).
     * 기존 코드(nativeScanCode() 사용부)와 동일하게 X11/Wayland 공통 nativeScanCode = evdev+8 가정.
     * AltGr 레이아웃은 Key_AltGr 로 별도 보고되어 아래 스킵에 그대로 걸린다(ISO_Level3 보호).
     * nativeScanCode 미제공(<=8)이면 기존 스킵 유지 — fail-safe. */
    const quint32 nsc = keyEvent->nativeScanCode();
    const bool bareRightAlt = (key == Qt::Key_Alt) && nsc > 8 && (nsc - 8) == 100 /* KEY_RIGHTALT */;
    if (!bareRightAlt &&
        (key == Qt::Key_Shift || key == Qt::Key_Control ||
         key == Qt::Key_Alt || key == Qt::Key_Meta ||
         key == Qt::Key_Super_L || key == Qt::Key_Super_R ||
         key == Qt::Key_Hyper_L || key == Qt::Key_Hyper_R ||
         key == Qt::Key_CapsLock || key == Qt::Key_NumLock ||
         key == Qt::Key_ScrollLock ||
         key == Qt::Key_AltGr)) {
        return false;
    }

    /* 앞 키가 낸 교체(AutoTypeFix·모음 끌어오기)가 아직 이벤트 루프에 밀려 있으면 먼저 적용한다. */
    {
        /* 중첩 루프 중 포커스 이동·컨텍스트 파괴가 일어날 수 있다 — 복귀 뒤 재검증한다. */
        QPointer<UnimInputContext> self(this);
        QPointer<QObject> focusBefore(m_focusObject);
        m_dbus->waitPendingAutoTypeFix();
        if (!self) return false;
        if (!m_dbus || !m_focusObject || m_focusObject != focusBefore.data()) return false;
    }

    /* 키 시점 surrounding 송신(HANJA_WORD_SPEC v1.6 §2.4.6, I6) — 한자키 직전 엔진이 최신
     * 문맥·선택을 알게 한다. Qt 모듈은 사용자 지정 hanja_keys 를 모르므로 매 키마다 보낸다.
     * anchor 를 알 수 없는 위젯이면 SELECTION_UNKNOWN 힌트로 다음 한자키 한 번의 대상③ 을 막는다. */
    m_surrounding->pushOnKey(m_focusObject);

    /* 한자 키 처리 (F9 또는 Hangul_Hanja) — Standalone: unim-gui-gtk 팝업 전담 */
    if (key == Qt::Key_F9 || key == Qt::Key_Hangul_Hanja) {
        if (m_dbus) {
            QString target;
            QList<UnimHanjaCandidate> candidates;
            if (m_dbus->getHanjaCandidates(target, candidates) && !candidates.isEmpty()) {
                UNIM_DEBUG(QString::asprintf("한자 후보 %d개 — Standalone popup 위임", candidates.size()));
                /* 후보 데이터 사용 안 함 — unim-gui-gtk 가 DBus 시그널로 팝업 표시 */
            } else {
                /* 한자 후보 없음 → 특수문자 후보 확인 */
                QString spTarget;
                QStringList spChars;
                QString spTopRow;
                if (m_dbus->getSpecialCharCandidates(spTarget, spChars, spTopRow) && !spChars.isEmpty()) {
                    UNIM_DEBUG(QString::asprintf("특수문자 후보 %d개 — Standalone popup 위임", spChars.size()));
                    /* 후보 데이터 사용 안 함 — unim-gui-gtk 가 DBus 시그널로 팝업 표시 */
                } else {
                    UNIM_DEBUG("한자/특수문자 후보 없음 → idle Hanja: emoji 트리거 위임");
                    quint32 mod_state_emoji = 0;
                    if (keyEvent->modifiers() & Qt::ShiftModifier)   mod_state_emoji |= (1 << 0);
                    if (keyEvent->modifiers() & Qt::ControlModifier) mod_state_emoji |= (1 << 2);
                    if (keyEvent->modifiers() & Qt::AltModifier)     mod_state_emoji |= (1 << 3);
                    if (keyEvent->modifiers() & Qt::MetaModifier)    mod_state_emoji |= (1 << 6); /* Super=Mod4 (from_x11_mask) */
                    /* repeat 태깅 — src/keycode/modifiers.rs 의 UNIM_KEY_REPEAT_MASK(1<<29)/UNIM_REPEAT_AWARE_MASK(1<<31)와 값 동기 */
                    mod_state_emoji |= 0x80000000u;                              /* UNIM_REPEAT_AWARE_MASK */
                    if (keyEvent->isAutoRepeat()) mod_state_emoji |= 0x20000000u; /* UNIM_KEY_REPEAT_MASK */
                    quint32 scanCode_emoji = keyEvent->nativeScanCode();
                    quint32 evdev_emoji = (scanCode_emoji > 8) ? (scanCode_emoji - 8) : 0;
                    (void)m_dbus->processKey(keyEvent->key(), evdev_emoji, mod_state_emoji);
                }
            }
        }
        return true;
    }

    /* 수정자 상태 변환 - DBus 호출용 비트필드 */
    quint32 mod_state = 0;
    if (keyEvent->modifiers() & Qt::ShiftModifier) mod_state |= (1 << 0);
    if (keyEvent->modifiers() & Qt::ControlModifier) mod_state |= (1 << 2);
    if (keyEvent->modifiers() & Qt::AltModifier) mod_state |= (1 << 3);
    if (keyEvent->modifiers() & Qt::MetaModifier) mod_state |= (1 << 6); /* Super=Mod4 (from_x11_mask) */
    /* NumLock=Mod2. Qt 수정자에는 없어 X11·Wayland 가 그대로 넘기는 XKB 비트를 본다(키패드 자판). */
    if (keyEvent->nativeModifiers() & (1 << 4)) mod_state |= (1 << 4);
    /* repeat 태깅 — src/keycode/modifiers.rs 의 UNIM_KEY_REPEAT_MASK(1<<29)/UNIM_REPEAT_AWARE_MASK(1<<31)와 값 동기 */
    mod_state |= 0x80000000u;                              /* UNIM_REPEAT_AWARE_MASK */
    if (keyEvent->isAutoRepeat()) mod_state |= 0x20000000u; /* UNIM_KEY_REPEAT_MASK */

    /* X11에서 nativeScanCode() = X11 keycode = evdev + 8 */
    quint32 scanCode = keyEvent->nativeScanCode();
    quint32 evdev_code = (scanCode > 8) ? (scanCode - 8) : 0;
    
    /* 키 값·스캔코드·evdev 는 글자를 복원할 수 있어 로그에 싣지 않는다
     * (민감 필드가 아니어도 — 비밀번호 칸을 못 알아본 앱이 있다). 수정자 상태만 남긴다. */
    UNIM_DEBUG(QString::asprintf("키 입력: state=%u%s", mod_state,
               unim_is_sensitive(m_contentPurpose) ? " (sensitive)" : ""));

    /* DBus를 통해 키 처리 */
    UnimDbusKeyResult result = m_dbus->processKey(keyEvent->key(), evdev_code, mod_state);

    UNIM_DEBUG(QString::asprintf("엔진 결과: consumed=%d, preedit=%s, commit=%s",
               result.consumed,
               qPrintable(unim_mask(m_contentPurpose, result.preedit)),
               qPrintable(unim_mask(m_contentPurpose, result.commit))));

    if (result.consumed) {
        /* 선택 영역 삭제 처리 — commit 도 preedit 도 없는 "빈 소비 키"(팝업 열림·내비·Esc·
         * 한/영 전환 등)는 아무것도 넣지 않으므로 선택을 지우지 않는다(HANJA_WORD_SPEC.md
         * §4.5). 이 조건은 삭제에만 건다 — 소비 판정에 걸면 그런 키가 return false 로
         * 앱에 새어 팝업 후보 숫자가 입력되고 Esc 가 앱에 닿는다(2026-09 L3 실측, GTK4
         * immodule.c 와 같은 구조). */
        if (m_focusObject && (!result.commit.isEmpty() || !result.preedit.isEmpty())) {
            QInputMethodQueryEvent query(Qt::ImAnchorPosition | Qt::ImCursorPosition);
            QCoreApplication::sendEvent(m_focusObject, &query);
            int anchorPos = query.value(Qt::ImAnchorPosition).toInt();
            int cursorPos = query.value(Qt::ImCursorPosition).toInt();

            if (anchorPos != cursorPos) {
                int start = std::min(anchorPos, cursorPos);
                int end = std::max(anchorPos, cursorPos);
                UNIM_DEBUG(QString::asprintf("Qt 선택 영역 삭제: start=%d, end=%d", start, end));
                
                QInputMethodEvent deleteEvent;
                deleteEvent.setCommitString("", start - cursorPos, end - start);
                QCoreApplication::sendEvent(m_focusObject, &deleteEvent);
            }
        }

        /* 커밋 처리 */
        if (!result.commit.isEmpty()) {
            commitString(result.commit);
        }

        /* preedit 업데이트 */
        m_composing = !result.preedit.isEmpty();
        updatePreedit();

        return true;
    } else {
        /* 엔진이 소비하지 않은 키: 커밋이 있으면 처리 (Enter, Tab 등) */
        if (!result.commit.isEmpty()) {
            commitString(result.commit);
            m_composing = false;
            updatePreedit();
        } else if (m_composing) {
            /* 조합 중이었다면 로컬 캐시의 preedit을 커밋 */
            UNIM_DEBUG("Bypassed non-text key while composing -> Committing current preedit");
            commit();
        }
    }

    return false;
}

QRectF UnimInputContext::keyboardRect() const
{
    return QRectF();
}

bool UnimInputContext::isAnimating() const
{
    return false;
}

void UnimInputContext::showInputPanel()
{
}

void UnimInputContext::hideInputPanel()
{
}

bool UnimInputContext::isInputPanelVisible() const
{
    return false;
}

QLocale UnimInputContext::locale() const
{
    return QLocale::Korean;
}

Qt::LayoutDirection UnimInputContext::inputDirection() const
{
    return Qt::LeftToRight;
}

void UnimInputContext::setFocusObject(QObject *object)
{
    UNIM_DEBUG(QString::asprintf("setFocusObject: object=%p", static_cast<void*>(object)));
    if (m_dbus) m_dbus->cancelPendingAutoTypeFix();

    if (m_focusObject && m_composing && m_dbus) {
        UNIM_DEBUG("setFocusObject: 조합 중, 커밋 수행");
        QString commitStr = m_dbus->focusOut();
        if (!commitStr.isEmpty()) {
            commitString(commitStr);
        }
        m_composing = false;
        updatePreedit();
    }
    m_focusObject = object;

    if (m_dbus && object) {
        m_dbus->focusIn(m_windowId);
        /* 대상③ 능력 선언(qt-common) — FocusIn 마다 보낸다(멱등). */
        m_surrounding->declareCapabilities();

        /* 입력 필드 목적 감지: purposeFromHints() 참고 (ImhHiddenText 만 차단하는
         * 정책 근거를 그쪽 주석에 정리). update(Qt::ImHints) 와 판정 로직을 공유한다. */
        QInputMethodQueryEvent query(Qt::ImHints);
        QCoreApplication::sendEvent(object, &query);
        Qt::InputMethodHints hints = static_cast<Qt::InputMethodHints>(
            query.value(Qt::ImHints).toInt());
        quint32 purpose = purposeFromHints(hints);
        m_contentPurpose = purpose;  /* 로그 마스킹 판정용 캐시 겸 update() dedupe 기준 */
        m_dbus->setContentType(purpose);
        UNIM_DEBUG(QString::asprintf("content_type 전달: hints=0x%x, purpose=%u",
                   static_cast<int>(hints), purpose));

        /* Surrounding text 전달 (qt-common) */
        m_surrounding->pushFocusInSnapshot(object, purpose);
    } else if (m_dbus) {
        /* 포커스 객체 소실(창 비활성화 등) — Normal 복귀.
         * 다음 포커스 필드의 purpose 는 위 분기에서 다시 명시 송신되므로, 여기서
         * 0 을 보내도 후속 조합을 막지 않는다 — 오히려 안 보내면 이전 필드가
         * Password 였을 때 그 상태가 다음 앱/필드로 새어나간다(크로스앱 누출).
         * m_contentPurpose 캐시도 함께 리셋해 update() 의 다음 비교 기준을 맞춘다. */
        if (m_contentPurpose != 0) {
            m_contentPurpose = 0;
            m_dbus->setContentType(0);
            UNIM_DEBUG("content_type 리셋: 포커스 소실 -> purpose=0");
        }
    }
}

void UnimInputContext::updatePreedit()
{
    if (!m_focusObject) {
        return;
    }

    QString preeditStr;
    if (m_dbus) {
        preeditStr = m_dbus->getPreedit();
    }

    QList<QInputMethodEvent::Attribute> attrs;
    if (!preeditStr.isEmpty()) {
        QTextCharFormat charFormat;
        charFormat.setUnderlineStyle(QTextCharFormat::SingleUnderline);
        attrs << QInputMethodEvent::Attribute(
            QInputMethodEvent::TextFormat,
            0,
            preeditStr.length(),
            charFormat
        );
    }

    QInputMethodEvent imEvent(preeditStr, attrs);
    QCoreApplication::sendEvent(m_focusObject, &imEvent);
}

void UnimInputContext::commitString(const QString &str)
{
    if (!m_focusObject || str.isEmpty()) {
        return;
    }

    QInputMethodEvent imEvent;
    imEvent.setCommitString(str);
    QCoreApplication::sendEvent(m_focusObject, &imEvent);
}
