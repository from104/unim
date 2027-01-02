/**
 * UNIM DBus Client for Qt IM Modules
 *
 * QtDBus를 사용하여 unim-daemon과 통신하는 클라이언트 헬퍼입니다.
 * Qt5/Qt6 IM 모듈에서 공통으로 사용됩니다.
 */

#ifndef UNIM_DBUS_CLIENT_HPP
#define UNIM_DBUS_CLIENT_HPP

#include <vector>
#include <QString>
#include <QStringList>
#include <QDBusConnection>
#include <QDBusInterface>
#include <QDBusMessage>
#include <QDBusReply>
#include <QObject>
#include <QElapsedTimer>
#include <QEventLoop>
#include <memory>
#include <functional>

/* DBus 서비스 정보 */
#define UNIM_DBUS_SERVICE       "org.atit.unim.InputMethod"
#define UNIM_DBUS_PATH          "/org/atit/unim/InputMethod"
#define UNIM_DBUS_INTERFACE     "org.atit.unim.InputMethod"
#define UNIM_DBUS_IC_INTERFACE  "org.atit.unim.InputContext"

/* 타임아웃 (밀리초) */
#define UNIM_DBUS_TIMEOUT_MS    500

/**
 * 키 처리 결과
 */
struct UnimDbusKeyResult {
    bool consumed;              /* 키가 소비되었는지 */
    QString preedit;            /* preedit 문자열 */
    QString commit;             /* commit 문자열 */
};

/**
 * 한자 후보 항목
 */
struct UnimHanjaCandidate {
    QString hanja;    /* 한자 문자열 */
    QString meaning;  /* 뜻풀이 */
};

/**
 * DBus 클라이언트 클래스
 */
class UnimDbusClient {
public:
    /**
     * 생성자
     * @param clientName 클라이언트 이름 (예: "qt6-unim")
     * @param windowId 창 식별자 (예: "qt6-ctx-0x12345")
     */
    explicit UnimDbusClient(const QString &clientName, const QString &windowId = QString());
    
    /**
     * 소멸자
     */
    ~UnimDbusClient();
    
    /**
     * 유효한 연결인지 확인
     */
    bool isValid() const;
    
    /**
     * 키 이벤트 처리
     * @param keyval GDK keyval (사용되지 않음, 향후 호환성용)
     * @param keycode 키코드 (evdev 형식)
     * @param state 수정자 상태 비트필드
     * @return 처리 결과
     */
    UnimDbusKeyResult processKey(quint32 keyval, quint32 keycode, quint32 state);
    
    /**
     * 포커스 획득 알림
     * @param windowId 창 식별자 (비어있으면 빈 문자열 전달)
     */
    void focusIn(const QString &windowId = QString());
    
    /**
     * 포커스 상실 알림
     * @return 커밋해야 할 문자열 (조합 중이었던 문자)
     */
    QString focusOut();
    
    /**
     * 입력 상태 초기화
     * @return 커밋해야 할 문자열 (조합 중이었던 문자)
     */
    QString reset();
    
    /**
     * 현재 preedit 문자열 가져오기
     */
    QString getPreedit() const;
    
    /**
     * 조합 중인지 확인
     */
    bool isComposing() const;

    /**
     * 커서 위치 보고 (팝업 포지셔닝용)
     * @param x 커서 X 좌표
     * @param y 커서 Y 좌표
     * @param width 커서 너비
     * @param height 커서 높이
     */
    void reportCursorRect(int x, int y, int width, int height);
    
    /**
     * 한자 후보 목록 조회
     * @param target 변환 대상 문자열 (출력)
     * @param candidates 후보 목록 (출력)
     * @return 성공 시 true
     */
    bool getHanjaCandidates(QString &target, QList<UnimHanjaCandidate> &candidates);
    
    /**
     * 한자 선택
     * @param index 선택할 인덱스 (0부터)
     * @param selectedHanja 선택된 한자 (출력)
     * @return 성공 시 true
     */
    bool selectHanja(quint32 index, QString &selectedHanja);
    
    /**
     * 한자 모드 취소
     */
    QString cancelHanja();
    
    /**
     * 특수문자 후보 목록 조회
     * @param target 변환 대상 초성 (출력)
     * @param characters 특수문자 배열 (출력)
     * @param topRow 영문 키맵 상단 행 레이블 (출력, 예: "QWERTYUIO")
     * @return 성공 시 true
     */
    bool getSpecialCharCandidates(QString &target, QStringList &characters, QString &topRow);
    
    /**
     * 특수문자 선택
     * @param index 선택할 인덱스 (0부터)
     * @param selectedChar 선택된 특수문자 (출력)
     * @return 성공 시 true
     */
    bool selectSpecialChar(quint32 index, QString &selectedChar);
    
    /**
     * 특수문자 모드 취소
     */
    QString cancelSpecialChar();

    /**
     * 입력 필드 목적 설정 (비밀번호/PIN 감지용)
     * @param purpose 목적 (0=Normal, 1=Password, 2=Pin, ...)
     */
    void setContentType(quint32 purpose);

    /**
     * Surrounding text 설정
     * @param text 텍스트
     * @param cursorPos 커서 위치 (문자 단위)
     * @param anchorPos 앵커 위치 (문자 단위)
     */
    void setSurroundingText(const QString &text, quint32 cursorPos, quint32 anchorPos);

    /**
     * 클라이언트 능력 선언 (fire-and-forget) — 0x1 교체 가능 / 0x2 선택 신뢰 / 0x4 포인터 힌트.
     * FocusIn 직후마다 보낸다(멱등). 보내지 않으면 0(대상③ 꺼짐).
     */
    void setClientCapabilities(quint32 caps);

    /**
     * surrounding 신선도·선택 힌트 (fire-and-forget).
     * kind: 1 KEY, 2 POINTER_PLAIN, 3 POINTER_SELECT, 4 선택 소유자 변경, 5 SELECTION_UNKNOWN
     * (kind≠1 이면 keyval·state 는 0).
     */
    void surroundingHint(quint32 kind, quint32 keyval, quint32 state);

    /**
     * ReplaceSurroundingText 콜백 설정 (대상③ 커서 주변 단어 교체, v1.6)
     * 커서 기준 앞 deleteBefore 자·뒤 deleteAfter 자(코드포인트)를 지우고 commitText 를 커밋하라는 요청.
     * expectText 는 지울 원문 — 콜백은 surrounding 을 다시 조회해 완전 일치할 때만 실행해야 한다.
     */
    using ReplaceSurroundingCallback = std::function<void(quint32 deleteBefore, quint32 deleteAfter, const QString &commitText, const QString &expectText)>;
    void setReplaceSurroundingCallback(ReplaceSurroundingCallback callback);

    /**
     * AutoTypeFix 콜백 설정
     * @param callback (delete_chars, commit_text, preedit_text)를 받는 콜백
     */
    using AutoTypeFixCallback = std::function<void(quint32 deleteChars, const QString &commitText, const QString &preeditText)>;
    void setAutoTypeFixCallback(AutoTypeFixCallback callback);

    /**
     * 교체 시그널(AutoTypefixApply) 적용 뒤 preedit 캐시를 맞춘다. 콜백이 앱에 교체를 실제로
     * 적용했을 때만 부른다(reset()/commit() 이 직후 빈 문자열을 돌려주는 것을 막는다).
     */
    void setPreeditCache(const QString &preedit);

    /**
     * 직전 processKey 응답이 교체 프레임처럼 보였으면(소비됐고 commit·preedit 이 모두 빔)
     * 응답 시각부터 짧은 상한 안에서 AutoTypefixApply 시그널이 처리될 때까지 이벤트 루프를
     * 돌린다. QDBus::Block 호출 동안 시그널은 이벤트 루프에 밀려 있어, 기다리지 않으면 다음 키가
     * 낡은 교체보다 먼저 처리된다. 기다릴 것이 없으면 즉시 돌아온다.
     */
    void waitPendingAutoTypeFix();

    /**
     * 대기 중인 교체 예상을 끄고 세대를 올린다. reset/commit/focusOut/포커스 변경 때 부른다.
     * 그 전 키가 낳은 늦은 AutoTypefixApply 는 세대가 달라 버려진다.
     */
    void cancelPendingAutoTypeFix();

    /**
     * CommitText 콜백 설정 (Standalone 팝업 마우스 클릭 커밋용)
     * @param callback 커밋할 텍스트를 받는 콜백
     */
    using CommitTextCallback = std::function<void(const QString &text)>;
    void setCommitTextCallback(CommitTextCallback callback);

    /**
     * 현재 한자 후보 목록의 즐겨찾기 상태 조회
     * @param states 상태 배열 (출력, candidates와 동일 순서)
     * @return 성공 시 true
     */
    bool getHanjaBookmarkStates(QList<bool> &states);

    /**
     * 한자 후보 즐겨찾기 토글 (엔진이 persist + 시그널 발행)
     * @param index 토글할 후보 인덱스
     * @return 성공 시 true
     */
    bool toggleHanjaBookmark(quint32 index);

    /**
     * 팝업 페이지 이동 (마우스 ◀/▶ 버튼 클릭용).
     *
     * @param direction 0 (or negative) = 이전, 1 (or positive) = 다음
     * @return 호출 성공 여부 (실제 변경은 PopupNavigate 시그널로 통지됨)
     *
     * 한자/특수/이모지 popup 모두에 동작. popup 비활성/단일 페이지면 데몬에서 no-op.
     */
    bool popupChangePage(qint32 direction);

    /**
     * HanjaBookmarkChanged 콜백 설정
     * @param callback (index, bookmarked)를 받는 콜백
     */
    using HanjaBookmarkChangedCallback = std::function<void(quint32 index, bool bookmarked)>;
    void setHanjaBookmarkChangedCallback(HanjaBookmarkChangedCallback callback);

    /**
     * HanjaCandidatesReordered 콜백 설정.
     *
     * 시그널 시그니처: (s, as, as, ab, u, i, i, i, b, b)
     *   target, hanjas[], meanings[], bookmarks[], new_cursor, page, sel_row, sel_col,
     *   bookmarked (새 상태), was_bookmarked (Phase 7 visual flash 용 직전 상태).
     *
     * 콜백은 후보·즐겨찾기·커서를 한 호출로 일괄 교체하기 위한 payload를 받는다.
     */
    using HanjaCandidatesReorderedCallback = std::function<void(
        const QString &target,
        const QList<UnimHanjaCandidate> &candidates,
        const QList<bool> &bookmarks,
        quint32 newCursor,
        qint32 page,
        qint32 selRow,
        qint32 selCol,
        bool bookmarked,
        bool wasBookmarked)>;
    void setHanjaCandidatesReorderedCallback(HanjaCandidatesReorderedCallback callback);

    /* =========================================
     * 이모지 팝업 시그널 (PR #4 emoji overhaul)
     * ========================================= */

    /**
     * 이모지 카테고리 메타 (id, name_ko, name_en, count) — `ShowEmojiPopupV2`
     * payload 의 `categories: a(sssu)` 와 1:1.
     */
    struct EmojiCategoryInfo {
        QString id;
        QString nameKo;
        QString nameEn;
        quint32 count;
    };

    /**
     * `ShowEmojiPopupV2` 시그널 콜백.
     *
     * 시그니처: (s, as, s, as, a(sssu), i, i, i, i)
     *   target_cat_id, items[], top_row, recent[], categories[], cx, cy, cw, ch.
     */
    using ShowEmojiPopupCallback = std::function<void(
        const QString &targetCatId,
        const QStringList &items,
        const QString &topRow,
        const QStringList &recent,
        const QList<EmojiCategoryInfo> &categories,
        qint32 cursorX,
        qint32 cursorY,
        qint32 cursorWidth,
        qint32 cursorHeight)>;
    void setShowEmojiPopupCallback(ShowEmojiPopupCallback callback);

    /**
     * `PopupNavigate` 시그널 콜백 — 한자/특수/이모지 공통.
     *
     * 시그니처: (i, i, i, i, i, i, i)
     *   page, total_pages, selected, rows, cols, sel_row, sel_col.
     */
    using PopupNavigateCallback = std::function<void(
        qint32 page, qint32 totalPages, qint32 selected,
        qint32 rows, qint32 cols, qint32 selRow, qint32 selCol)>;
    void setPopupNavigateCallback(PopupNavigateCallback callback);

    /**
     * `HidePopup` 시그널 콜백 — 인자 없음.
     */
    using HidePopupCallback = std::function<void()>;
    void setHidePopupCallback(HidePopupCallback callback);

    /**
     * `CommitEmoji(s)` RPC — 셀 클릭/Enter 시 emoji 커밋.
     *
     * 엔진이 popup_state 갱신 + Recent MRU 업데이트 + HidePopup 시그널 발행한다.
     */
    bool commitEmoji(const QString &emoji);

private:
    QDBusConnection m_bus;
    QString m_contextPath;
    QString m_preeditCache;
    bool m_isComposing;
    bool m_connected;
    /// dedupe: reset()/focusOut() 이 커밋 문자열을 동기 반환한 직후 데몬이 같은
    /// 값을 CommitText 시그널로 또 발행하므로, 그 값을 기억했다가 1회만 skip 한다.
    /// 이걸 통과시키면 앱이 이미 캐럿을 옮긴 뒤라 같은 글자가 한 번 더 박힌다.
    /// GTK 모듈의 pending_skip_commit 과 같은 방식.
    QString m_pendingSkipCommit;
    AutoTypeFixCallback m_autoTypeFixCallback;
    /// 교체 시그널이 올 것으로 예상되는 응답을 받은 시각(없으면 invalid).
    QElapsedTimer m_autoFixExpectedSince;
    bool m_autoFixExpected = false;
    QEventLoop *m_autoFixWaitLoop = nullptr;
    /// 교체 세대. cancelPendingAutoTypeFix() 가 올리고, 응답 시점의 값(`m_autoFixReplyEpoch`)과 다른
    /// 시그널은 버린다.
    quint32 m_autoFixEpoch = 0;
    quint32 m_autoFixReplyEpoch = 0;
    /// 대기 루프 중 이 객체가 파괴됐는지 알리는 표식(소멸자가 false 로 바꾼다).
    std::shared_ptr<bool> m_alive = std::make_shared<bool>(true);
    ReplaceSurroundingCallback m_replaceSurroundingCallback;
    CommitTextCallback m_commitTextCallback;
    HanjaBookmarkChangedCallback m_hanjaBookmarkCallback;
    HanjaCandidatesReorderedCallback m_hanjaReorderedCallback;
    ShowEmojiPopupCallback m_showEmojiPopupCallback;
    PopupNavigateCallback m_popupNavigateCallback;
    HidePopupCallback m_hidePopupCallback;

    friend class UnimAutoTypeFixReceiver;
    friend class UnimReplaceSurroundingReceiver;
    /// 생성한 시그널 수신 객체들 (소멸자에서 delete).
    std::vector<QObject *> m_receivers;

    friend class UnimCommitTextReceiver;
    friend class UnimHanjaBookmarkReceiver;
    friend class UnimHanjaCandidatesReorderedReceiver;
    friend class UnimShowEmojiPopupReceiver;
    friend class UnimPopupNavigateReceiver;
    friend class UnimHidePopupReceiver;
};

/**
 * AutoTypeFix DBus 시그널 수신 헬퍼 (QObject 필요)
 */
class UnimAutoTypeFixReceiver : public QObject {
    Q_OBJECT
public:
    explicit UnimAutoTypeFixReceiver(UnimDbusClient *client, QObject *parent = nullptr)
        : QObject(parent), m_client(client) {}
public slots:
    void onAutoTypefixApply(quint32 deleteChars, const QString &commitText, const QString &preeditText);
private:
    UnimDbusClient *m_client;
};

/**
 * ReplaceSurroundingText DBus 시그널 수신 헬퍼 (QObject 필요)
 */
class UnimReplaceSurroundingReceiver : public QObject {
    Q_OBJECT
public:
    explicit UnimReplaceSurroundingReceiver(UnimDbusClient *client, QObject *parent = nullptr)
        : QObject(parent), m_client(client) {}
public slots:
    void onReplaceSurroundingText(quint32 deleteBefore, quint32 deleteAfter,
                                  const QString &commitText, const QString &expectText);
private:
    UnimDbusClient *m_client;
};

/**
 * CommitText DBus 시그널 수신 헬퍼 (QObject 필요)
 */
class UnimCommitTextReceiver : public QObject {
    Q_OBJECT
public:
    explicit UnimCommitTextReceiver(UnimDbusClient *client, QObject *parent = nullptr)
        : QObject(parent), m_client(client) {}
public slots:
    void onCommitText(const QString &text);
private:
    UnimDbusClient *m_client;
};

/**
 * HanjaBookmarkChanged DBus 시그널 수신 헬퍼 (QObject 필요)
 */
class UnimHanjaBookmarkReceiver : public QObject {
    Q_OBJECT
public:
    explicit UnimHanjaBookmarkReceiver(UnimDbusClient *client, QObject *parent = nullptr)
        : QObject(parent), m_client(client) {}
public slots:
    void onHanjaBookmarkChanged(quint32 index, bool bookmarked);
private:
    UnimDbusClient *m_client;
};

/**
 * HanjaCandidatesReordered DBus 시그널 수신 헬퍼 (QObject 필요)
 *
 * 시그니처: (s, as, as, ab, u, i, i, i, b). QtDBus는 ab(bool 배열)을
 * QDBusArgument로 디마샬링하므로 본 receiver는 generic QDBusMessage 슬롯으로
 * 받아 직접 파싱한다 (GTK 측 패턴과 동일).
 */
class UnimHanjaCandidatesReorderedReceiver : public QObject {
    Q_OBJECT
public:
    explicit UnimHanjaCandidatesReorderedReceiver(UnimDbusClient *client, QObject *parent = nullptr)
        : QObject(parent), m_client(client) {}
public slots:
    void onReordered(const QDBusMessage &msg);
private:
    UnimDbusClient *m_client;
};

/**
 * ShowEmojiPopupV2 시그널 수신 헬퍼 (PR #4)
 *
 * 시그니처: (s, as, s, as, a(sssu), i, i, i, i). a(sssu) struct array 는
 * QtDBus 자동 디마샬링이 어려워 generic QDBusMessage 슬롯으로 받아 직접
 * 파싱한다 (HanjaCandidatesReordered 와 동일 패턴).
 */
class UnimShowEmojiPopupReceiver : public QObject {
    Q_OBJECT
public:
    explicit UnimShowEmojiPopupReceiver(UnimDbusClient *client, QObject *parent = nullptr)
        : QObject(parent), m_client(client) {}
public slots:
    void onShowEmoji(const QDBusMessage &msg);
private:
    UnimDbusClient *m_client;
};

/**
 * PopupNavigate 시그널 수신 헬퍼 (PR #4)
 *
 * 시그니처: (i, i, i, i, i, i, i) — 자동 디마샬링 가능.
 */
class UnimPopupNavigateReceiver : public QObject {
    Q_OBJECT
public:
    explicit UnimPopupNavigateReceiver(UnimDbusClient *client, QObject *parent = nullptr)
        : QObject(parent), m_client(client) {}
public slots:
    void onPopupNavigate(qint32 page, qint32 totalPages, qint32 selected,
                          qint32 rows, qint32 cols, qint32 selRow, qint32 selCol);
private:
    UnimDbusClient *m_client;
};

/**
 * HidePopup 시그널 수신 헬퍼 (PR #4) — 인자 없음.
 */
class UnimHidePopupReceiver : public QObject {
    Q_OBJECT
public:
    explicit UnimHidePopupReceiver(UnimDbusClient *client, QObject *parent = nullptr)
        : QObject(parent), m_client(client) {}
public slots:
    void onHidePopup();
private:
    UnimDbusClient *m_client;
};

#endif /* UNIM_DBUS_CLIENT_HPP */
