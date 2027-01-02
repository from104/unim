/**
 * UNIM GTK4 Input Method Module
 *
 * GTK4 애플리케이션에서 한글 입력을 제공하는 IM 모듈입니다.
 * DBus를 통해 unim-daemon과 통신합니다.
 */

#include <gtk/gtk.h>
#include <gtk/gtkimmodule.h>
#include <gdk/gdk.h>
#include <gdk/gdkevents.h>
#include <gio/gio.h>
#include <string.h>
#include <stdint.h>
#include <stdbool.h>

/* DBus 클라이언트 헤더 */
#include "unim_dbus_client.h"
#include "unim_surrounding_word.h"

/* X11 위치 계산을 위한 헤더 */
#ifdef GDK_WINDOWING_X11
#include <gdk/x11/gdkx.h>
#include <X11/Xlib.h>
#include <X11/extensions/XTest.h>
#endif

/* 모듈 정보 */
#define UNIM_IM_CONTEXT_ID "unim"
#define UNIM_IM_CONTEXT_NAME "UNIM 한글 입력기"

#ifndef GTK_IM_MODULE_EXTENSION_POINT_NAME
#define GTK_IM_MODULE_EXTENSION_POINT_NAME "gtk-im-module"
#endif

/* 타입 정의 */
#define UNIM_TYPE_IM_CONTEXT (unim_im_context_get_type())
G_DECLARE_FINAL_TYPE(UnimIMContext, unim_im_context, UNIM, IM_CONTEXT, GtkIMContext)

/* AutoTypeFix 토글 핫키 1개 — keysym 과 요구 수정자 마스크 쌍.
 * 엔진의 `[수정자+]*KeyName` 정확-일치 문법과 판정을 맞춘다 (지정하지 않은
 * 수정자가 눌리면 불일치). mods 는 UNIM_HOTKEY_MOD_* 비트. */
typedef struct {
    guint keyval;
    guint mods;
} UnimAtfHotkey;

struct _UnimIMContext {
    GtkIMContext parent;
    UnimDbusContext *dbus_ctx;  /* DBus 클라이언트 컨텍스트 */
    gboolean is_focused;
    gchar *window_id;           /* 창 식별자 */
    GtkWidget *client_widget;   /* 입력 위젯 참조 (좌표 변환용) */

    /* 주변 텍스트 정보 캐시 */
    gchar *surrounding_text;
    gint cursor_index;    /* 바이트 오프셋 */
    gint selection_index; /* 바이트 오프셋 */

    /* 현재 입력 필드 목적 (focus 시 갱신). 1=Password, 2=Pin 이면 dev 로그의
     * 내용 필드(keyval·commit·preedit·surrounding)를 "***"로 마스킹해 평문 잔류 방지. */
    guint content_purpose;

    GdkRectangle cursor_area;           /* 커서 위치 (위젯 로컬 좌표) */

    /* 한자/특수문자 키 설정 캐시 */
    guint *hanja_keysyms;              /* 설정 기반 한자키 keysym 배열 */
    gsize n_hanja_keysyms;             /* 배열 크기 */

    /* AutoTypeFix 토글 핫키 캐시 (enabled/forward/reverse 3목록 합집합).
     * 프런트는 "데몬으로 보낼지" 만 판정하고 실제 토글은 데몬이 수행하므로
     * 종류별로 나눌 필요가 없다. */
    UnimAtfHotkey *atf_hotkeys;
    gsize n_atf_hotkeys;

    /* 마지막으로 emit한 preedit (ghostty 등 IM-state 잠금 방지용).
     * 실제로 변경됐을 때만 preedit-changed 시그널 emit */
    gchar *last_preedit;

    /* AutoTypeFix XTest 폴백용 (delete_surrounding 미지원 앱 — Electron 등) */
    guint autofix_bs_pending;        /* 자가 주입 BackSpace 잔여 수 */
    gchar *autofix_commit_text;      /* 지연 commit 텍스트 */
    gchar *autofix_preedit_text;     /* 지연 preedit 텍스트 */
    guint autofix_idle_id;          /* 지연 commit idle source — 파괴 시 제거 */
    /* 교체(XTest BS 체인) 중 들어온 키. 지연 commit 뒤에 다시 처리한다 — 먼저 엔진에 보내면
     * 주입 BS 가 그 키의 글자를 지운다(모음 끌어오기는 낱말 한가운데서 교체한다). */
    GPtrArray *autofix_held_keys;
    guint autofix_inject_id;         /* BackSpace 뗌 대기 후 주입 timeout source */
    guint autofix_inject_tries;
    /* 마지막 키가 Ctrl+Z 면 그 직전의 조합, 아니면 NULL. 교정 되돌리기를 포기할 때 되살린다. */
    gchar *autofix_undo_preedit;
    guint autofix_stale_bs;          /* focus_out 으로 버린 체인의, 이미 나간 주입 BS 잔여 수 */
    gint64 autofix_stale_until;      /* stale 계수 만료 시각(monotonic µs) */
    gboolean autofix_reset_pending;  /* 체인 중 온 reset — 교체를 마친 뒤 수행 */
    gint64 autofix_drop_until;       /* reset 으로 끈 신호 대기 창의 늦은 교체 신호 1건을 버리는 마감 */
    guint autofix_replay_id;         /* 보류 키 재처리 timeout source (키 하나씩) */
    gint64 autofix_expect_until;     /* 교체 신호를 기다리는 마감(monotonic us). 0 이면 없음 */
    /* 교정이 넣은 글자 수와, 그 자리부터 지금까지 문서에 들어간 글자 수. 조합이 없을 때의 BackSpace 는
     * 앱에 바로 넘기지만, 교정된 글까지 지울 차례면 데몬에 보내 친 글로 되돌리게 한다. 되돌릴지는 데몬이
     * 정한다. 0 이면 지켜볼 교정이 없다. */
    glong autofix_fixed_chars;
    glong autofix_page_chars;
    gint64 autofix_last_key;         /* 마지막으로 키를 받은 시각(monotonic us) */
    gboolean autofix_undoing;        /* 마지막으로 보낸 글쇠가 BackSpace·Ctrl+Z: 이때 오는 교체는 되돌리기다 */
    GQueue *autofix_queued;          /* 체인 중 도착한 교체 요청(UnimAutofixReq), 체인 뒤에 순서대로 적용 */

    /* 데몬 popup 세션 활성 여부 (Show*Popup* 시그널 → TRUE, HidePopup → FALSE).
     * Emoji popup 은 idle 트리거라 is_composing=FALSE 인데, 그러면 nav 키가
     * IM 우회 (앱 전달) 되어 popup 조작 불가. popup 가시 중엔 우회 차단. */
    gboolean popup_active;

    /* ReplaceSurroundingText 검증용 retrieve-surrounding 중에는 set_surrounding 이
     * 데몬으로 SetSurroundingText 를 보내지 않는다(검증 조회가 엔진 상태를 바꾸지 않게). */
    gboolean suppress_surrounding_send;
};

G_DEFINE_DYNAMIC_TYPE(UnimIMContext, unim_im_context, GTK_TYPE_IM_CONTEXT)

/* 함수 선언 */
static void unim_im_context_dispose(GObject *obj);
static gboolean unim_im_context_filter_keypress(GtkIMContext *context, GdkEvent *event);
static void unim_im_context_focus_in(GtkIMContext *context);
static void unim_im_context_focus_out(GtkIMContext *context);
static void unim_im_context_reset(GtkIMContext *context);
static void unim_im_context_get_preedit_string(GtkIMContext *context, char **str,
                                                PangoAttrList **attrs, int *cursor_pos);
static void unim_im_context_set_cursor_location(GtkIMContext *context, GdkRectangle *area);
static void unim_im_context_set_client_widget(GtkIMContext *context, GtkWidget *widget);
static void unim_im_context_set_surrounding(GtkIMContext *context, const char *text,
                                             int len, int cursor_index);
static void unim_im_context_set_surrounding_with_selection(GtkIMContext *context, const char *text,
                                                            int len, int cursor_index, int selection_index);

/* Standalone popup 시그널 핸들러 */
static void on_show_emoji_popup(const gchar *target_cat_id,
                                const gchar * const *items, gsize item_count,
                                const gchar *top_row,
                                const gchar * const *recent, gsize recent_count,
                                const UnimEmojiCategoryMeta *categories, gsize category_count,
                                gint cursor_x, gint cursor_y,
                                gint cursor_width, gint cursor_height,
                                gpointer user_data);
static void on_hide_popup(gpointer user_data);

/* 디버그 로깅 시스템 */
static gboolean unim_debug_enabled = FALSE;
static gboolean unim_debug_checked = FALSE;

#include <stdio.h>
#include <stdarg.h>
#include <time.h>
#include <unistd.h>
#include <glib/gstdio.h>

/* 호스트 프로세스 이름을 sanitize 한 형태로 반환. 실패 시 "unknown".
 * 반환값은 g_free 로 해제. */
static gchar *
unim_log_process_name(void)
{
    gchar *contents = NULL;
    gchar *name = NULL;
    if (g_file_get_contents("/proc/self/comm", &contents, NULL, NULL) && contents) {
        name = g_strstrip(contents);
    }
    if (!name || !*name) {
        g_free(contents);
        return g_strdup("unknown");
    }
    gchar *out = g_strdup(name);
    g_free(contents);
    for (gchar *p = out; *p; p++) {
        if (!(g_ascii_isalnum(*p) || *p == '-' || *p == '_')) *p = '-';
    }
    return out;
}

/* 윈도우 세션·앱(프로세스)별 로그 파일 경로 계산.
 *   ~/.unim-log/{session-tag}_{YYYY-MM-DD}_{progname}-{pid}.log
 *   session-tag 우선순위: XDG_SESSION_ID > WAYLAND_DISPLAY > DISPLAY.
 *   progname/pid 는 호스트 프로세스 (GTK IM 모듈은 호스트 앱 안에서 동작).
 * 반환값은 g_free 로 해제해야 한다. 실패 시 NULL.
 */
static gchar *
unim_log_resolve_path(void)
{
    const gchar *home = g_get_home_dir();
    if (!home) return NULL;

    gchar *log_dir = g_build_filename(home, ".unim-log", NULL);
    g_mkdir_with_parents(log_dir, 0700);

    const gchar *xdg = g_getenv("XDG_SESSION_ID");
    const gchar *wl = g_getenv("WAYLAND_DISPLAY");
    const gchar *x11 = g_getenv("DISPLAY");
    gchar *raw_tag = NULL;
    if (xdg && *xdg) {
        raw_tag = g_strdup_printf("xdg-%s", xdg);
    } else if (wl && *wl) {
        raw_tag = g_strdup_printf("wl-%s", wl);
    } else if (x11 && *x11) {
        raw_tag = g_strdup_printf("x11-%s", x11);
    } else {
        raw_tag = g_strdup("unknown");
    }
    for (gchar *p = raw_tag; *p; p++) {
        if (!(g_ascii_isalnum(*p) || *p == '-' || *p == '_')) *p = '-';
    }

    time_t now;
    time(&now);
    struct tm *tm_info = localtime(&now);
    char date[16];
    strftime(date, sizeof(date), "%Y-%m-%d", tm_info);

    gchar *progname = unim_log_process_name();
    pid_t pid = getpid();

    gchar *fname = g_strdup_printf("%s_%s_%s-%d.log", raw_tag, date, progname, (int)pid);
    gchar *path = g_build_filename(log_dir, fname, NULL);

    g_free(raw_tag);
    g_free(progname);
    g_free(fname);
    g_free(log_dir);
    return path;
}

/* 중앙 로깅 함수 - 콘솔과 파일에 동시 출력 */
static void
unim_log_message(const char *module, const char *format, ...)
{
    if (!unim_debug_enabled) return;

    va_list args;
    char message[1024];
    char timestamp[32];
    char log_line[2048];
    time_t now;
    struct tm *tm_info;

    /* 메시지 포맷팅 */
    va_start(args, format);
    vsnprintf(message, sizeof(message), format, args);
    va_end(args);

    /* 타임스탬프 생성 */
    time(&now);
    tm_info = localtime(&now);
    strftime(timestamp, sizeof(timestamp), "%Y/%m/%d %H:%M:%S", tm_info);

    /* 로그 라인 생성 */
    snprintf(log_line, sizeof(log_line), "[%s] - [%s] - %s", timestamp, module, message);

    /* 콘솔 출력 */
    g_print("%s\n", log_line);

    /* 파일 출력 */
    gchar *log_path = unim_log_resolve_path();
    if (log_path) {
        FILE *f = fopen(log_path, "a");
        if (f) {
            fprintf(f, "%s\n", log_line);
            fclose(f);
        }
        g_free(log_path);
    }
}

#define UNIM_DEBUG(fmt, ...) \
    unim_log_message("GTK4_IM", fmt, ##__VA_ARGS__)

/* 민감 필드(비밀번호/PIN) 여부 — content_purpose 1=Password, 2=Pin(ContentPurpose). */
static inline gboolean
unim_is_sensitive(UnimIMContext *unim)
{
    return unim && (unim->content_purpose == 1 || unim->content_purpose == 2);
}

/* dev 로그용 내용 표기 — 사용자 입력 평문은 남기지 않고 길이("(N자)")만 찍는다
 * (HANJA_WORD_SPEC §2.8). 민감 필드(비밀번호/PIN)는 "***". NULL 은 0자.
 * 한 로그 호출에 여러 번 써도 되도록 스레드 로컬 링 버퍼 4칸을 돌려 쓴다. */
static inline const char *
unim_mask(UnimIMContext *unim, const char *text)
{
    static __thread char bufs[4][24];
    static __thread unsigned slot;

    if (unim_is_sensitive(unim)) {
        return "***";
    }
    char *buf = bufs[slot++ & 3];
    g_snprintf(buf, sizeof(bufs[0]), "(%ld자)", text ? (long)g_utf8_strlen(text, -1) : 0L);
    return buf;
}

static void
unim_check_debug_env(void)
{
    if (!unim_debug_checked) {
        const char *env = g_getenv("UNIM_DEVELOP");
        if (env && g_strcmp0(env, "1") == 0) {
            unim_debug_enabled = TRUE;
            unim_log_message("GTK4_IM", "디버그 모드 활성화 (UNIM_DEVELOP=1)");
        }
        unim_debug_checked = TRUE;
    }
}

/* GtkInputPurpose → UNIM ContentPurpose 변환.
 * GTK InputPurpose 값 체계는 IBus.InputPurpose/Qt::ImHints 와는 별개 열거형이며,
 * Clutter(GNOME_EXT 트랙)와 달리 GTK 자체 enum 에 PIN 값이 이미 있어 hints 기반
 * 폴백이 불필요하다. */
static guint
gtk_input_purpose_to_unim(GtkInputPurpose purpose)
{
    switch (purpose) {
        case GTK_INPUT_PURPOSE_PASSWORD: return 1; /* Password */
        case GTK_INPUT_PURPOSE_PIN:      return 2; /* Pin */
        case GTK_INPUT_PURPOSE_EMAIL:    return 3; /* Email */
        case GTK_INPUT_PURPOSE_NUMBER:   return 4; /* Number */
        case GTK_INPUT_PURPOSE_URL:      return 5; /* Url */
        case GTK_INPUT_PURPOSE_TERMINAL: return 6; /* Terminal */
        default:                         return 0; /* Normal */
    }
}

/* 입력 필드 목적(purpose) 판정.
 * 1차: GtkIMContext 자신의 input-purpose 프로퍼티(GTK 코어 GtkIMContext 기반
 * 클래스가 자체 저장 — 업스트림 im-ibus.so 와 동일 패턴, strings 로 확인됨:
 * im-ibus.so 에 "input-purpose"/"input-hints" 문자열 존재). WebKitGTK(Epiphany)
 * 등은 client_widget 이 GTK_IS_TEXT/GTK_IS_EDITABLE 이 아니라 위젯 역질의로는
 * 절대 못 잡지만, 자신의 GtkIMContext 프로퍼티는 직접 세팅하므로 이 경로로
 * password 필드가 잡힌다(구 결함2: client_widget 게이트 안에서만 판정하던 버그).
 *
 * 2차 폴백: 1차가 FREE_FORM(미설정/기본값)일 때만 client_widget 역질의 —
 * 컨텍스트 프로퍼티를 세팅하지 않는 구형/커스텀 위젯 대비, 무회귀 유지. */
static GtkInputPurpose
unim_get_effective_purpose(UnimIMContext *unim)
{
    GtkIMContext *context = GTK_IM_CONTEXT(unim);
    GtkInputPurpose purpose = GTK_INPUT_PURPOSE_FREE_FORM;

    g_object_get(context, "input-purpose", &purpose, NULL);

    if (purpose == GTK_INPUT_PURPOSE_FREE_FORM && unim->client_widget) {
        if (GTK_IS_TEXT(unim->client_widget)) {
            g_object_get(unim->client_widget, "input-purpose", &purpose, NULL);
        } else if (GTK_IS_EDITABLE(unim->client_widget)) {
            GParamSpec *pspec = g_object_class_find_property(
                G_OBJECT_GET_CLASS(unim->client_widget), "input-purpose");
            if (pspec) {
                g_object_get(unim->client_widget, "input-purpose", &purpose, NULL);
            }
        }
    }

    return purpose;
}

/* 판정 결과를 데몬에 전송. unim->content_purpose 를 "마지막으로 전송한 값"
 * 캐시로 겸용해 dedupe 한다(로그 마스킹 판정에도 동일 필드를 이미 사용 중 —
 * unim_is_sensitive/unim_mask 참조).
 *   force=TRUE  : focus_in 전용 — client_widget 유무와 무관하게 무조건 재확인
 *                 전송해 이전 컨텍스트의 stale purpose 잔존을 차단
 *                 (fail-safe, GNOME_EXT 트랙과 동일 규약).
 *   force=FALSE : mid-focus notify 핸들러 전용 — 값이 실제로 바뀔 때만 전송
 *                 (호출 빈도가 높을 수 있어 스팸 방지 필수). */
static void
unim_update_content_purpose(UnimIMContext *unim, gboolean force)
{
    if (!unim->dbus_ctx) return;

    GtkInputPurpose purpose = unim_get_effective_purpose(unim);
    guint unim_purpose = gtk_input_purpose_to_unim(purpose);

    if (!force && unim_purpose == unim->content_purpose) return;

    unim->content_purpose = unim_purpose;  /* 로그 마스킹 판정 + 다음 dedupe 기준 */
    unim_dbus_set_content_type(unim->dbus_ctx, unim_purpose);
    UNIM_DEBUG("content_type 전송: gtk_purpose=%d, unim_purpose=%u",
               (int)purpose, unim_purpose);
}

/* mid-focus 갱신 — 포커스 유지 중 앱이 input-purpose/input-hints 를 바꾸는
 * 경우(예: 비밀번호 표시/숨김 토글 버튼)를 재포커스 없이 즉시 반영한다.
 * input-hints 구독은 현재 gtk_input_purpose_to_unim() 판정에 영향을 주지
 * 않는다(GTK InputHints 에는 hidden-text 계열이 없고, GTK InputPurpose 는
 * Clutter 와 달리 PIN 을 이미 자체 값으로 가져 힌트 폴백이 불필요하다) — 다만
 * 향후 힌트 기반 판정을 추가할 때 갱신 누락이 없도록 함께 구독해 둔다. */
static void
unim_on_notify_content_purpose(GObject *object, GParamSpec *pspec, gpointer user_data)
{
    (void)pspec;
    (void)user_data;
    unim_update_content_purpose(UNIM_IM_CONTEXT(object), FALSE);
}

static void
unim_im_context_class_init(UnimIMContextClass *klass)
{
    GObjectClass *object_class = G_OBJECT_CLASS(klass);
    GtkIMContextClass *im_class = GTK_IM_CONTEXT_CLASS(klass);

    object_class->dispose = unim_im_context_dispose;

    im_class->filter_keypress = (gboolean (*)(GtkIMContext *, GdkEvent *))unim_im_context_filter_keypress;
    im_class->focus_in = unim_im_context_focus_in;
    im_class->focus_out = unim_im_context_focus_out;
    im_class->reset = unim_im_context_reset;
    im_class->get_preedit_string = unim_im_context_get_preedit_string;
    im_class->set_cursor_location = unim_im_context_set_cursor_location;
    im_class->set_client_widget = unim_im_context_set_client_widget;
    im_class->set_surrounding = unim_im_context_set_surrounding;
    im_class->set_surrounding_with_selection = unim_im_context_set_surrounding_with_selection;
}

static void
unim_im_context_class_finalize(UnimIMContextClass *klass)
{
}

/* preedit 전이를 GTK4 IM 프로토콜에 맞춰 안전하게 emit.
 *   "" → "" : 시그널 없음
 *   "" → "X": preedit-start + preedit-changed
 *   "X" → "Y": preedit-changed
 *   "X" → "" : preedit-changed + preedit-end
 * preedit-end를 빠뜨리면 ghostty 등 일부 GTK4 앱이 IM 활성 상태로 잠겨
 * 이후 non-text 키 전파를 차단함. 모든 preedit 변경은 이 함수로 통일. */
static void
unim_emit_preedit(UnimIMContext *unim, const gchar *new_preedit)
{
    GtkIMContext *context = GTK_IM_CONTEXT(unim);
    if (new_preedit == NULL) new_preedit = "";

    if (g_strcmp0(unim->last_preedit, new_preedit) == 0) {
        return;
    }

    const gboolean was_empty = (unim->last_preedit == NULL || unim->last_preedit[0] == '\0');
    const gboolean now_empty = (new_preedit[0] == '\0');

    g_free(unim->last_preedit);
    unim->last_preedit = g_strdup(new_preedit);

    if (was_empty && !now_empty) {
        g_signal_emit_by_name(context, "preedit-start");
        g_signal_emit_by_name(context, "preedit-changed");
    } else if (!was_empty && now_empty) {
        g_signal_emit_by_name(context, "preedit-changed");
        g_signal_emit_by_name(context, "preedit-end");
    } else {
        g_signal_emit_by_name(context, "preedit-changed");
    }
}

/* 체인 중 도착해 대기하는 교체 요청 */
typedef struct {
    guint delete_chars;
    gchar *commit;
    gchar *preedit;
} UnimAutofixReq;

static void
unim_autofix_req_free(UnimAutofixReq *req)
{
    g_free(req->commit);
    g_free(req->preedit);
    g_free(req);
}

/* XTest 폴백 교체 상태를 모두 버린다(focus_out·reset·파괴). 보류 키와 대기 요청은 포커스가 바뀐 뒤
 * 다른 창에 닿으면 안 되므로 재처리하지 않고 버린다. source 콜백 안에서 부르는 호출자는 자기
 * source id 를 먼저 0 으로 만든다. */
static void
unim_autofix_cancel(UnimIMContext *unim)
{
    gboolean injected = unim->autofix_bs_pending > 0 && unim->autofix_inject_id == 0;
    if (unim->autofix_idle_id) {
        g_source_remove(unim->autofix_idle_id);
        unim->autofix_idle_id = 0;
    }
    if (unim->autofix_inject_id) {
        g_source_remove(unim->autofix_inject_id);
        unim->autofix_inject_id = 0;
    }
    if (unim->autofix_replay_id) {
        g_source_remove(unim->autofix_replay_id);
        unim->autofix_replay_id = 0;
    }
    /* 주입이 이미 나갔다면(timer 없음, 잔여 BS 있음) 그 BS 가 곧 이 컨텍스트로 돌아온다. 짧게
     * 기억해 자가 주입으로 삼키게 한다. */
    if (injected) {
        unim->autofix_stale_bs = unim->autofix_bs_pending;
        unim->autofix_stale_until = g_get_monotonic_time() + 1000000;
    }
    unim->autofix_bs_pending = 0;
    unim->autofix_inject_tries = 0;
    g_clear_pointer(&unim->autofix_commit_text, g_free);
    g_clear_pointer(&unim->autofix_preedit_text, g_free);
    g_clear_pointer(&unim->autofix_undo_preedit, g_free);
    g_clear_pointer(&unim->autofix_held_keys, g_ptr_array_unref);
    unim->autofix_expect_until = 0;
    unim->autofix_reset_pending = FALSE;
    unim->autofix_drop_until = 0;
    if (unim->autofix_queued) {
        g_queue_free_full(unim->autofix_queued, (GDestroyNotify)unim_autofix_req_free);
        unim->autofix_queued = NULL;
    }
}

static void unim_im_context_do_reset(UnimIMContext *unim);
static void unim_autofix_apply(UnimIMContext *unim, guint delete_chars,
                               const gchar *commit_text, const gchar *preedit_text);

static void unim_autofix_replay_schedule(UnimIMContext *unim);

/* BackSpace 를 보내기 전인 교체를 포기한다. 되돌리기였으면 떠 있던 조합을 확정해 교정된 글을
 * 그대로 두고, 보류한 키는 이어서 처리한다. */
static void
autofix_abandon(UnimIMContext *unim)
{
    gchar *live = g_steal_pointer(&unim->autofix_undo_preedit);
    GPtrArray *held = g_steal_pointer(&unim->autofix_held_keys);
    UNIM_DEBUG("AutoTypeFix 교체 포기 (되돌리기=%d)", live != NULL);
    unim->autofix_bs_pending = 0; /* 보낸 BackSpace 가 없다 */
    unim_autofix_cancel(unim);
    if (live && live[0] != '\0')
        g_signal_emit_by_name(GTK_IM_CONTEXT(unim), "commit", live);
    g_free(live);
    unim->autofix_held_keys = held;
    unim_autofix_replay_schedule(unim);
}

/* AutoTypeFix 지연 commit 콜백 (XTest BackSpace 처리 완료 후 실행) */
#ifdef GDK_WINDOWING_X11
/* Ctrl·Alt·Super 가 눌려 있는가. */
static gboolean
autofix_command_mods_down(Display *xd)
{
    Window w;
    int i;
    guint mask = 0;
    XQueryPointer(xd, DefaultRootWindow(xd), &w, &w, &i, &i, &i, &i, &mask);
    return (mask & (ControlMask | Mod1Mask | Mod4Mask)) != 0;
}

/* 지연 BackSpace 주입: BackSpace 키가 눌려 있으면 기다렸다가(최대 0.5초) 주입한다. Ctrl+Z 가 낸
 * 교체(교정 되돌리기)면 Ctrl 도 뗄 때까지(최대 10초) 기다린다. 눌린 채 보내면 앱이 Ctrl+BackSpace 로
 * 받아 낱말을 통째로 지운다. 끝내 떼지 않으면 되돌리기를 포기하고 교정된 글을 그대로 둔다. */
static gboolean
autofix_inject_bs_cb(gpointer user_data)
{
    UnimIMContext *unim = (UnimIMContext *)user_data;
    if (!unim->is_focused) {
        /* 포커스를 잃었으면 다른 창으로 BackSpace 를 보내지 않는다. */
        unim->autofix_inject_id = 0;
        unim_autofix_cancel(unim);
        UNIM_DEBUG("AutoTypeFix BackSpace 주입 중단: 포커스 없음");
        return G_SOURCE_REMOVE;
    }
    Display *xd = gdk_x11_display_get_xdisplay(gdk_display_get_default());
    KeyCode kc = XKeysymToKeycode(xd, GDK_KEY_BackSpace);
    char keys[32];
    XQueryKeymap(xd, keys);
    gboolean down = (keys[kc / 8] & (1 << (kc % 8))) != 0;
    gboolean mods = autofix_command_mods_down(xd);
    if ((down && unim->autofix_inject_tries < 100) || (mods && unim->autofix_inject_tries < 2000)) {
        unim->autofix_inject_tries++;
        return G_SOURCE_CONTINUE;
    }
    if (mods) {
        unim->autofix_inject_id = 0;
        autofix_abandon(unim);
        return G_SOURCE_REMOVE;
    }
    for (guint i = 0; i < unim->autofix_bs_pending; i++) {
        XTestFakeKeyEvent(xd, kc, True, 0);
        XTestFakeKeyEvent(xd, kc, False, 0);
    }
    XFlush(xd);
    UNIM_DEBUG("AutoTypeFix XTest BackSpace x%u 주입 (뗌 대기 %u회)",
               unim->autofix_bs_pending, unim->autofix_inject_tries);
    unim->autofix_inject_id = 0;
    return G_SOURCE_REMOVE;
}
#endif

#define UNIM_AUTOFIX_HELD_MAX 32

/* 교체 체인 중인가 — 주입 BS 가 남았거나 지연 commit 이 아직 안 돌았다. */
/* 교체 신호를 기다리는 중인가. 키 응답이 교체 프레임 모양(소비, commit·preedit 모두 빔)이면
 * 데몬은 AutoTypefixApply 를 응답보다 먼저 보냈지만, call_sync 응답 뒤 메인 루프가 한 번 돌아야
 * 신호가 디스패치된다. 그 사이 온 키를 먼저 처리하면 교체가 뒤 키 결과를 지운다. */
#define UNIM_AUTOFIX_EXPECT_US (25 * 1000)

/* 교체 보류 경로(신호 대기 창·BS 체인·보류 키 재처리)는 X11 전용이다. 다른 디스플레이에서는
 * 보류한 글자 아닌 키를 다시 넣을 수단이 없다. */
static gboolean
unim_autofix_x11(void)
{
#ifdef GDK_WINDOWING_X11
    return GDK_IS_X11_DISPLAY(gdk_display_get_default());
#else
    return FALSE;
#endif
}

static gboolean
unim_autofix_expecting(UnimIMContext *unim)
{
    if (unim->autofix_expect_until == 0)
        return FALSE;
    if (g_get_monotonic_time() < unim->autofix_expect_until)
        return TRUE;
    unim->autofix_expect_until = 0;
    return FALSE;
}

static gboolean
unim_autofix_busy(UnimIMContext *unim)
{
    return unim->autofix_bs_pending > 0 || unim->autofix_idle_id != 0
           || unim->autofix_replay_id != 0
           || unim_autofix_expecting(unim);
}

/* 주입 BS 가 남았거나 지연 commit 이 아직 안 돌았다 — 새 교체는 이 체인 뒤로 미룬다. */
static gboolean
unim_autofix_chain_active(UnimIMContext *unim)
{
    return unim->autofix_bs_pending > 0 || unim->autofix_idle_id != 0;
}

static void
unim_autofix_hold(UnimIMContext *unim, GdkEvent *ev_ref)
{
    if (!unim->autofix_held_keys)
        unim->autofix_held_keys = g_ptr_array_new_with_free_func((GDestroyNotify)gdk_event_unref);
    g_ptr_array_add(unim->autofix_held_keys, ev_ref);
}

/* 엔진이 소비하지 않은 보류 키를 앱에 넘긴다. 원래 이벤트는 이미 IM 이 삼켰으므로 글자는
 * commit 으로, 글자가 아닌 키(Enter·방향키 등)는 XTest 로 다시 넣는다(이 경로 자체가 X11 전용). */
static void
unim_autofix_deliver_unconsumed(UnimIMContext *unim, GdkEvent *ev)
{
    guint kv = gdk_key_event_get_keyval(ev);
    gunichar uc = gdk_keyval_to_unicode(kv);
    if (uc >= 0x20 && uc != 0x7f) {
        gchar buf[8];
        buf[g_unichar_to_utf8(uc, buf)] = '\0';
        g_signal_emit_by_name(GTK_IM_CONTEXT(unim), "commit", buf);
        return;
    }
#ifdef GDK_WINDOWING_X11
    if (GDK_IS_X11_DISPLAY(gdk_display_get_default())) {
            Display *xd = gdk_x11_display_get_xdisplay(gdk_display_get_default());
        guint kc = gdk_key_event_get_keycode(ev);
        XTestFakeKeyEvent(xd, kc, True, 0);
        XTestFakeKeyEvent(xd, kc, False, 0);
        XFlush(xd);
    }
#endif
}

/* 보류 키 재처리는 키 하나를 보낼 때마다 메인 루프를 한 번 돌린다. 그 키가 낳은 AutoTypefixApply
 * 신호가 도착해 적용된(또는 체인으로 대기 중인) 뒤에야 다음 키를 엔진에 보낸다. */
#define UNIM_AUTOFIX_REPLAY_GAP_MS 3

static gboolean unim_autofix_replay_step_cb(gpointer user_data);

static void
unim_autofix_replay_schedule(UnimIMContext *unim)
{
    if (unim->autofix_replay_id != 0 || unim_autofix_chain_active(unim))
        return;
    if (!unim->autofix_held_keys || unim->autofix_held_keys->len == 0)
        return;
    unim->autofix_replay_id =
        g_timeout_add(UNIM_AUTOFIX_REPLAY_GAP_MS, unim_autofix_replay_step_cb, unim);
}

/* 체인이 끝난 뒤: 대기 중인 교체 요청을 순서대로 적용하고(새 체인이 시작되면 멈춘다), 이어서
 * 보류 키 재처리를 예약한다. */
static void
unim_autofix_continue(UnimIMContext *unim)
{
    while (unim->autofix_queued && !g_queue_is_empty(unim->autofix_queued)
           && !unim_autofix_chain_active(unim)) {
        UnimAutofixReq *req = g_queue_pop_head(unim->autofix_queued);
        UNIM_DEBUG("AutoTypeFix 대기 교체 적용: delete=%u", req->delete_chars);
        unim_autofix_apply(unim, req->delete_chars, req->commit, req->preedit);
        unim_autofix_req_free(req);
    }
    if (unim->autofix_reset_pending && !unim_autofix_chain_active(unim)) {
        /* 미룬 reset: 교체가 세운 preedit 을 데몬 reset 이 commit 으로 확정한다. */
        unim->autofix_reset_pending = FALSE;
        unim_im_context_do_reset(unim);
    }
    unim_autofix_replay_schedule(unim);
}

static gboolean
unim_autofix_replay_step_cb(gpointer user_data)
{
    UnimIMContext *unim = (UnimIMContext *)user_data;
    unim->autofix_replay_id = 0;

    if (!unim->is_focused) {
        UNIM_DEBUG("AutoTypeFix 보류 키 버림: 포커스 없음");
        unim_autofix_cancel(unim);
        return G_SOURCE_REMOVE;
    }
    GPtrArray *keys = unim->autofix_held_keys;
    if (!keys || keys->len == 0 || unim_autofix_chain_active(unim))
        return G_SOURCE_REMOVE; /* 체인이 있으면 그 지연 commit 이 끝나고 다시 예약한다 */
    if (unim_autofix_expecting(unim)) {
        /* 아직 신호를 기다린다. 꺼내면 다시 보류돼 순서가 바뀌므로 그대로 두고 다시 본다. */
        unim_autofix_replay_schedule(unim);
        return G_SOURCE_REMOVE;
    }

    GdkEvent *ev = g_ptr_array_steal_index(keys, 0);
    UNIM_DEBUG("AutoTypeFix 보류 키 재처리 (남은=%u)", keys->len);
    if (!unim_im_context_filter_keypress(GTK_IM_CONTEXT(unim), ev))
        unim_autofix_deliver_unconsumed(unim, ev);
    gdk_event_unref(ev);

    /* 재처리 중 cancel 이 불렸을 수 있다(keys 는 이미 해제됨) — unim 쪽 필드로 다시 본다. */
    unim_autofix_replay_schedule(unim);
    return G_SOURCE_REMOVE;
}

static gboolean
autofix_deferred_commit_cb(gpointer user_data)
{
    UnimIMContext *unim = (UnimIMContext *)user_data;
    GtkIMContext *context = GTK_IM_CONTEXT(unim);

    if (!unim->is_focused) {
        /* 포커스를 잃었으면 아무것도 삽입하지 않는다. */
        unim->autofix_idle_id = 0;
        unim_autofix_cancel(unim);
        UNIM_DEBUG("AutoTypeFix 지연 commit 중단: 포커스 없음");
        return G_SOURCE_REMOVE;
    }

    UNIM_DEBUG("AutoTypeFix 지연 commit: %s, preedit=%s",
               unim_mask(unim, unim->autofix_commit_text),
               unim_mask(unim, unim->autofix_preedit_text));

    if (unim->autofix_commit_text && unim->autofix_commit_text[0] != '\0') {
        g_signal_emit_by_name(context, "commit", unim->autofix_commit_text);
    }

    if (unim->autofix_preedit_text && unim->autofix_preedit_text[0] != '\0') {
        unim_dbus_set_preedit_cache(unim->dbus_ctx, unim->autofix_preedit_text);
        unim_emit_preedit(unim, unim->autofix_preedit_text);
    } else {
        unim_emit_preedit(unim, "");
    }

    g_clear_pointer(&unim->autofix_commit_text, g_free);
    g_clear_pointer(&unim->autofix_preedit_text, g_free);

    unim->autofix_idle_id = 0;
    unim_autofix_continue(unim);
    return G_SOURCE_REMOVE;
}

/* CommitText 콜백: Standalone 팝업 마우스 클릭 시 커밋 */
static void
on_commit_text(const gchar *text, gpointer user_data)
{
    UnimIMContext *unim = (UnimIMContext *)user_data;
    GtkIMContext *context = GTK_IM_CONTEXT(user_data);
    if (text && text[0] != '\0') {
        UNIM_DEBUG("CommitText 시그널 수신: %s", unim_mask(unim, text));
        /* 데몬이 지금 보이는 조합 글자를 확정해 보낸 경우(모아치기 유휴 확정은 조합 글자
         * 그대로, 외부 입력원 CommitExternalText 는 조합 글자 + 외부 글자 한 덩어리)에만
         * 조합창을 비운다 — 받은 글이 보이는 조합 글자로 시작하면 그 경우로 본다.
         * 비우지 않으면 확정된 글자가 조합창에 한 번 더 보이고, FocusOut 로컬 폴백이
         * 중복 커밋할 수 있다. 글자가 다르면(이모지·한자 팝업 클릭, 늦게 온 Reset 메아리)
         * 조합창을 건드리지 않는다 — 기존 동작 그대로. */
        /* 조합 글자가 그대로 확정된 것이 아니면(음성·팝업) 데몬도 되돌리기를 버린다. */
        gboolean own = FALSE;
        if (unim->dbus_ctx && unim_dbus_is_composing(unim->dbus_ctx)) {
            gchar *shown = unim_dbus_get_preedit(unim->dbus_ctx);
            own = g_strcmp0(text, shown) == 0;
            if (shown && shown[0] != '\0' && g_str_has_prefix(text, shown)) {
                unim_dbus_set_preedit_cache(unim->dbus_ctx, "");
                unim_emit_preedit(unim, "");
            }
            g_free(shown);
        }
        unim->autofix_page_chars += g_utf8_strlen(text, -1);
        if (!own)
            unim->autofix_fixed_chars = 0;
        g_signal_emit_by_name(context, "commit", text);
    }
}

/* ReplaceSurroundingText 콜백(대상③ 단어 교체, HANJA_WORD_SPEC v1.6 §2.4b.5)
 *
 * 커서 앞 a자·뒤 b자를 지우고 commit_text 를 커밋한다. 데몬 캐시가 낡았을 수 있으므로
 * surrounding 을 다시 묻고, 선택이 없으며 구간이 expect_text 와 완전 일치할 때만 실행한다.
 * delete_surrounding 이 실패하면 커밋하지 않는다(XTest 폴백 금지 — 오삭제 방지).
 * 확정 실행 본체는 gtk-common 의 unim_sw_replace_exec 이고, 여기는 GTK API 어댑터만 둔다.
 * 로그에는 a·b·길이·이유만 남긴다(평문 금지). */
static gboolean
sw_is_focused(gpointer ctx)
{
    return ((UnimIMContext *)ctx)->is_focused;
}

static gboolean
sw_is_sensitive(gpointer ctx)
{
    return unim_is_sensitive((UnimIMContext *)ctx);
}

static gboolean
sw_fetch_surrounding(gpointer ctx, const gchar **text, gint *cursor_byte,
                     gint *anchor_byte, gboolean *has_selection)
{
    UnimIMContext *unim = (UnimIMContext *)ctx;
    gboolean handled = FALSE;

    /* surrounding 재조회 — 검증 조회는 데몬에 보내지 않는다 */
    g_clear_pointer(&unim->surrounding_text, g_free);
    unim->suppress_surrounding_send = TRUE;
    g_signal_emit_by_name(GTK_IM_CONTEXT(unim), "retrieve-surrounding", &handled);
    unim->suppress_surrounding_send = FALSE;

    if (!handled || !unim->surrounding_text) return FALSE;
    *text = unim->surrounding_text;
    *cursor_byte = unim->cursor_index;
    *anchor_byte = unim->selection_index;
    *has_selection = (unim->selection_index != unim->cursor_index);
    return TRUE;
}

static gboolean
sw_delete_surrounding(gpointer ctx, gint offset, gint n_chars)
{
    return gtk_im_context_delete_surrounding(GTK_IM_CONTEXT(ctx), offset, n_chars);
}

static void
sw_commit(gpointer ctx, const gchar *text)
{
    g_signal_emit_by_name(GTK_IM_CONTEXT(ctx), "commit", text);
}

static const UnimSwReplaceOps sw_replace_ops = {
    .is_focused = sw_is_focused,
    .is_sensitive = sw_is_sensitive,
    .fetch_surrounding = sw_fetch_surrounding,
    .delete_surrounding = sw_delete_surrounding,
    .commit = sw_commit,
};

static void
on_replace_surrounding(guint delete_before, guint delete_after,
                       const gchar *commit_text, const gchar *expect_text,
                       gpointer user_data)
{
    const gchar *reason = unim_sw_replace_exec(&sw_replace_ops, user_data,
                                               delete_before, delete_after,
                                               commit_text, expect_text);
    UNIM_DEBUG("대상③ 교체: a=%u, b=%u, commit=%ld자, reason=%s",
               delete_before, delete_after,
               commit_text ? (long)g_utf8_strlen(commit_text, -1) : 0L, reason);
}

/* AutoTypeFix 교체 한 건 적용: delete_surrounding + commit + preedit */
static void
unim_autofix_apply(UnimIMContext *unim, guint delete_chars, const gchar *commit_text,
                   const gchar *preedit_text)
{
    GtkIMContext *context = GTK_IM_CONTEXT(unim);

    unim->autofix_stale_bs = 0;
    if (unim_is_sensitive(unim)) {
        UNIM_DEBUG("AutoTypeFix 무시: 민감 칸");
        return;
    }

    UNIM_DEBUG("AutoTypeFix 적용: delete=%u, commit=%s, preedit=%s",
               delete_chars, unim_mask(unim, commit_text), unim_mask(unim, preedit_text));

    /* 포커스가 없으면 무시 (다른 프론트엔드가 처리 중) */
    if (!unim->is_focused) {
        UNIM_DEBUG("AutoTypeFix 무시: 포커스 없음");
        return;
    }

    unim->autofix_page_chars = commit_text ? g_utf8_strlen(commit_text, -1) : 0;
    unim->autofix_fixed_chars = unim->autofix_page_chars
        + (preedit_text ? g_utf8_strlen(preedit_text, -1) : 0);
    if (commit_text && g_str_has_suffix(commit_text, " "))
        unim->autofix_fixed_chars--;
    if (unim->autofix_undoing)
        unim->autofix_fixed_chars = 0;
    unim->autofix_undoing = FALSE;

    /* 커서 앞의 글자를 삭제 */
    gboolean deleted = FALSE;
    /* 키패드 자판의 숫자패드 '-' 는 (1, "", "") 로 온다. 글자를 지우지 않고 BackSpace 글쇠를 보내
     * 선택 영역도 평소처럼 지워지게 한다. XTest 를 쓸 수 없으면 아래에서 한 글자를 지운다. */
    gboolean key_backspace = delete_chars == 1 && unim_autofix_x11()
        && (!commit_text || !commit_text[0]) && (!preedit_text || !preedit_text[0]);
    if (delete_chars > 0 && !key_backspace) {
        deleted = gtk_im_context_delete_surrounding(context,
                                                    -(gint)delete_chars,
                                                    (gint)delete_chars);
    }

    /* delete_surrounding 미지원 앱 (Electron 등) → XTest BackSpace 주입 */
    if (!deleted && delete_chars > 0) {
#ifdef GDK_WINDOWING_X11
        if (GDK_IS_X11_DISPLAY(gdk_display_get_default())) {
            Display *xdisplay = gdk_x11_display_get_xdisplay(gdk_display_get_default());
            KeyCode bs_keycode = XKeysymToKeycode(xdisplay, GDK_KEY_BackSpace);

            /* 지연 commit 데이터 저장 */
            unim->autofix_bs_pending = delete_chars;
            g_free(unim->autofix_commit_text);
            unim->autofix_commit_text = g_strdup(commit_text);
            g_free(unim->autofix_preedit_text);
            unim->autofix_preedit_text = g_strdup(preedit_text);

            /* XTest로 BackSpace 주입. 사용자의 ⌫ 가 이 교체를 낸 경우(끌어오기 되돌리기) 그 키가
             * 아직 눌려 있으면 주입한 press 가 반복으로 접혀 사라진다 → 뗄 때까지 기다린다. */
            (void)bs_keycode;
            unim->autofix_inject_tries = 0;
            if (unim->autofix_inject_id == 0 && autofix_inject_bs_cb(unim) == G_SOURCE_CONTINUE)
                unim->autofix_inject_id = g_timeout_add(5, autofix_inject_bs_cb, unim);
            return; /* commit/preedit은 filter_keypress에서 지연 처리 */
        }
#endif
        /* Non-X11 fallback: \b */
        gchar *bs = g_malloc(delete_chars + 1);
        memset(bs, '\b', delete_chars);
        bs[delete_chars] = '\0';
        g_signal_emit_by_name(context, "commit", bs);
        g_free(bs);
        UNIM_DEBUG("AutoTypeFix delete_surrounding 실패 → \\b x%u 폴백", delete_chars);
    }

    /* 교정 텍스트 커밋 */
    if (commit_text && commit_text[0] != '\0') {
        g_signal_emit_by_name(context, "commit", commit_text);
    }

    /* preedit 설정 (마지막 음절을 조합 상태로) */
    if (preedit_text && preedit_text[0] != '\0') {
        unim_dbus_set_preedit_cache(unim->dbus_ctx, preedit_text);
        unim_emit_preedit(unim, preedit_text);
    } else {
        unim_emit_preedit(unim, "");
    }
}

/* ShowEmojiPopupV2 시그널 핸들러 — Standalone 모드: popup_active 마킹만 */
static void
on_show_emoji_popup(const gchar *target_cat_id,
                     const gchar * const *items,
                     gsize item_count,
                     const gchar *top_row,
                     const gchar * const *recent,
                     gsize recent_count,
                     const UnimEmojiCategoryMeta *categories,
                     gsize category_count,
                     gint cursor_x,
                     gint cursor_y,
                     gint cursor_width,
                     gint cursor_height,
                     gpointer user_data)
{
    (void)target_cat_id; (void)items; (void)item_count; (void)top_row;
    (void)recent; (void)recent_count; (void)categories; (void)category_count;
    (void)cursor_x; (void)cursor_y; (void)cursor_width; (void)cursor_height;
    UnimIMContext *unim = UNIM_IM_CONTEXT(user_data);
    if (!unim) return;

    /* Standalone: unim-gui-gtk 가 팝업 전담. nav 키 우회를 막기 위해 플래그만 세운다. */
    unim->popup_active = TRUE;
}

/* HidePopup 시그널 핸들러 — Standalone 모드: popup_active 해제만 */
static void
on_hide_popup(gpointer user_data)
{
    UnimIMContext *unim = UNIM_IM_CONTEXT(user_data);
    if (!unim) return;

    /* Popup 세션 종료 — nav 키 우회 차단 해제 */
    unim->popup_active = FALSE;
}

/* AutoTypeFix 콜백. XTest BS 체인이 진행 중이면 요청을 덮어쓰지 않고 대기열에 넣어 체인이 끝난 뒤
 * 도착 순서대로 적용한다(요청마다 삭제 수는 앞선 교체가 끝난 상태를 전제로 계산돼 있다). */
static void
on_auto_typefix(guint delete_chars, const gchar *commit_text,
                const gchar *preedit_text, gpointer user_data)
{
    UnimIMContext *unim = (UnimIMContext *)user_data;

    if (unim->autofix_drop_until != 0) {
        gboolean live = g_get_monotonic_time() < unim->autofix_drop_until;
        unim->autofix_drop_until = 0;
        if (live) {
            UNIM_DEBUG("AutoTypeFix 늦은 교체 신호 버림 (reset 이 신호 대기 창을 껐다)");
            return;
        }
    }

    if (unim->is_focused && unim_autofix_chain_active(unim)) {
        UnimAutofixReq *req = g_new0(UnimAutofixReq, 1);
        req->delete_chars = delete_chars;
        req->commit = g_strdup(commit_text);
        req->preedit = g_strdup(preedit_text);
        if (!unim->autofix_queued)
            unim->autofix_queued = g_queue_new();
        g_queue_push_tail(unim->autofix_queued, req);
        UNIM_DEBUG("AutoTypeFix 교체 중 새 교체 대기: delete=%u (대기=%u)",
                   delete_chars, g_queue_get_length(unim->autofix_queued));
        return;
    }
    unim->autofix_expect_until = 0;
    unim_autofix_apply(unim, delete_chars, commit_text, preedit_text);
    /* 신호를 기다리며 보류한 키가 있으면 이어서 보낸다(BS 체인이 시작됐으면 그 뒤로 미뤄진다). */
    unim_autofix_replay_schedule(unim);
}

/* AutoTypeFix 토글 핫키 3목록과 음성 입력 토글 핫키를 DBus 설정에서 읽어 캐시에 채운다.
 * (음성 입력 핫키도 같은 이유로 같은 캐시를 쓴다 — 실제 처리는 데몬이 한다.)
 *
 * 프런트가 이 목록을 아는 이유는 오직 하나 — idle 상태의 F키 바이패스에
 * 걸려 데몬까지 가지 못하는 것을 막기 위해서다. 실제 토글 처리는 데몬이 한다.
 *
 * 한계: 한자키 캐시와 마찬가지로 컨텍스트 생성 시 1회만 로드한다. 설정 변경은
 * 새 IM 컨텍스트(=새 입력 위젯/앱)부터 반영된다. 엔진 쪽은 set_atf_hotkeys()
 * 로 hot-reload 되지만 GTK IM 모듈에는 설정 변경 시그널 구독 경로가 없다. */
static void
unim_load_atf_hotkeys(UnimIMContext *context)
{
    static const gchar * const keys[] = {
        "auto_typefix_toggle_enabled_keys",
        "auto_typefix_toggle_forward_keys",
        "auto_typefix_toggle_reverse_keys",
        "voice_toggle_keys",
        "screen_keyboard_keys",
        "keypad_keys",
        /* 상용구 등록·되돌리기 단축키 — 수정자 조합·기능키 우회에서 빼 데몬에 닿게 한다. */
        "snippet_register_keys",
        "snippet_undo_keys",
    };

    context->atf_hotkeys = NULL;
    context->n_atf_hotkeys = 0;
    if (!context->dbus_ctx) return;

    GArray *acc = g_array_new(FALSE, FALSE, sizeof(UnimAtfHotkey));

    for (gsize k = 0; k < G_N_ELEMENTS(keys); k++) {
        gchar *value = unim_dbus_get_config(context->dbus_ctx, keys[k]);
        if (value && value[0]) {
            gchar **specs = g_strsplit(value, ",", -1);
            for (gsize i = 0; specs[i] != NULL; i++) {
                g_strstrip(specs[i]);
                if (specs[i][0] == '\0') continue;

                UnimAtfHotkey hk;
                if (unim_parse_hotkey_spec(specs[i], &hk.keyval, &hk.mods)) {
                    g_array_append_val(acc, hk);
                } else {
                    UNIM_DEBUG("ATF 핫키 파싱 실패 (무시): '%s'", specs[i]);
                }
            }
            g_strfreev(specs);
        }
        g_free(value);
    }

    /* 항목이 있으면 segment 를 그대로 넘겨받고, 비었으면 해제하고 NULL 을 받는다 */
    context->n_atf_hotkeys = acc->len;
    context->atf_hotkeys = (UnimAtfHotkey *)g_array_free(acc, acc->len == 0);

    UNIM_DEBUG("ATF 토글 핫키 %zu개 로드", context->n_atf_hotkeys);
}

/* 현재 키 이벤트가 캐시된 ATF 토글 핫키와 일치하는가 (정확-일치).
 * mod_bits 는 UNIM_HOTKEY_MOD_* 레이아웃이며 Lock 류는 이미 제외돼 있어야 한다. */
static gboolean
unim_is_atf_hotkey(UnimIMContext *context, guint keyval, guint mod_bits)
{
    for (gsize i = 0; i < context->n_atf_hotkeys; i++) {
        /* 글자 핫키는 소문자 keyval 로 저장돼 있다(Shift·CapsLock 으로 대소문자가 바뀜) */
        if (context->atf_hotkeys[i].keyval == gdk_keyval_to_lower(keyval) &&
            context->atf_hotkeys[i].mods == mod_bits) {
            return TRUE;
        }
    }
    return FALSE;
}

static void
unim_im_context_init(UnimIMContext *context)
{
    unim_check_debug_env();

    /* 창 식별자 생성 (컨텍스트 포인터 기반) */
    const gchar *prgname = g_get_prgname();
    context->window_id = g_strdup_printf("%s:gtk4-ctx-%p",
        prgname ? prgname : "unknown", (void*)context);

    /* DBus 클라이언트 생성 (window_id 포함) */
    context->dbus_ctx = unim_dbus_context_new("gtk4-unim", context->window_id);

    /* AutoTypeFix 시그널 콜백 등록 */
    if (context->dbus_ctx) {
        unim_dbus_set_auto_typefix_callback(context->dbus_ctx, on_auto_typefix, context);
        unim_dbus_set_commit_text_callback(context->dbus_ctx, on_commit_text, context);
        unim_dbus_set_replace_surrounding_callback(context->dbus_ctx, on_replace_surrounding, context);
    }

    /* 입력 필드 목적(purpose) mid-focus 갱신 구독 — 재포커스 없이 앱이
     * input-purpose/input-hints 를 바꾸는 경우를 즉시 반영한다. 이 컨텍스트
     * 자신에게 건 시그널이라 dispose 시 GObject 가 자동 해제(별도 해제 불요). */
    g_signal_connect(context, "notify::input-purpose",
                      G_CALLBACK(unim_on_notify_content_purpose), NULL);
    g_signal_connect(context, "notify::input-hints",
                      G_CALLBACK(unim_on_notify_content_purpose), NULL);

    context->is_focused = FALSE;
    context->surrounding_text = NULL;
    context->cursor_index = 0;
    context->selection_index = 0;
    context->last_preedit = g_strdup("");
    memset(&context->cursor_area, 0, sizeof(GdkRectangle));

    /* Standalone popup 시그널 핸들러 — popup_active 플래그 관리용 */
    if (context->dbus_ctx) {
        unim_dbus_set_show_emoji_popup_callback(
            context->dbus_ctx, on_show_emoji_popup, context);
        unim_dbus_set_hide_popup_callback(
            context->dbus_ctx, on_hide_popup, context);
    }
    
    /* 한자키 설정 로드 */
    context->hanja_keysyms = NULL;
    context->n_hanja_keysyms = 0;
    if (context->dbus_ctx) {
        gchar *hanja_keys_str = unim_dbus_get_config(context->dbus_ctx, "hanja_keys");
        if (hanja_keys_str && hanja_keys_str[0]) {
            gchar **keys = g_strsplit(hanja_keys_str, ",", -1);
            gsize n = g_strv_length(keys);
            context->hanja_keysyms = g_new0(guint, n);
            gsize count = 0;
            for (gsize i = 0; i < n; i++) {
                g_strstrip(keys[i]);
                guint kv = unim_keycode_name_to_gdk_keyval(keys[i]);
                if (kv != 0) {
                    context->hanja_keysyms[count++] = kv;
                }
            }
            context->n_hanja_keysyms = count;
            g_strfreev(keys);
        }
        g_free(hanja_keys_str);
    }
    /* 설정 로드 실패 시 기본값 사용 */
    if (context->n_hanja_keysyms == 0) {
        context->hanja_keysyms = g_new(guint, 2);
        context->hanja_keysyms[0] = GDK_KEY_Hangul_Hanja;
        context->hanja_keysyms[1] = GDK_KEY_F9;
        context->n_hanja_keysyms = 2;
    }

    /* AutoTypeFix 토글 핫키 로드 */
    unim_load_atf_hotkeys(context);
    
    if (context->dbus_ctx) {
        UNIM_DEBUG("IMContext 초기화 완료 (window_id: %s)", context->window_id);
    } else {
        UNIM_DEBUG("IMContext 초기화 (DBus 연결 실패)");
    }
}

static void
unim_im_context_dispose(GObject *obj)
{
    UnimIMContext *context = UNIM_IM_CONTEXT(obj);

    unim_autofix_cancel(context);

    if (context->dbus_ctx) {
        unim_dbus_context_free(context->dbus_ctx);
        context->dbus_ctx = NULL;
    }

    g_free(context->window_id);
    context->window_id = NULL;
    
    g_free(context->hanja_keysyms);
    context->hanja_keysyms = NULL;
    context->n_hanja_keysyms = 0;

    g_free(context->atf_hotkeys);
    context->atf_hotkeys = NULL;
    context->n_atf_hotkeys = 0;

    g_free(context->surrounding_text);
    context->surrounding_text = NULL;

    g_free(context->last_preedit);
    context->last_preedit = NULL;

    g_free(context->autofix_commit_text);
    context->autofix_commit_text = NULL;
    g_free(context->autofix_preedit_text);
    context->autofix_preedit_text = NULL;

    G_OBJECT_CLASS(unim_im_context_parent_class)->dispose(obj);
}

/* 커서 위치로부터 화면 절대 좌표 계산 (X11 framebuffer 물리 픽셀 기준)
 *
 * GTK4 좌표 단위 정리:
 *   cursor_area, p_out, surface_tx/ty  → 논리 픽셀 (CSS px, scale_factor 로 나뉜 값)
 *   XTranslateCoordinates abs_x/abs_y  → X11 framebuffer 물리 픽셀
 *   XMoveWindow / popup_positioning.rs → 물리 픽셀 기대
 *
 * 따라서 논리 좌표에 scale_factor 를 곱해 물리 픽셀로 변환한 뒤 abs_x/abs_y 를 더해야 한다.
 * fractional 스케일(예: 1.25×) 환경은 GDK 내부에서 반올림되므로 정수 scale_factor 로 충분.
 */
static void
calculate_popup_position(UnimIMContext *unim, gint *out_x, gint *out_y)
{
    gint popup_x = unim->cursor_area.x;
    gint popup_y = unim->cursor_area.y + unim->cursor_area.height;

    if (unim->client_widget) {
        GtkNative *native = gtk_widget_get_native(unim->client_widget);
        if (native) {
            /* 위젯→native 위젯 좌표 변환 (논리 픽셀) */
            graphene_point_t p_in = GRAPHENE_POINT_INIT(
                (float)unim->cursor_area.x,
                (float)(unim->cursor_area.y + unim->cursor_area.height));
            graphene_point_t p_out;
            if (gtk_widget_compute_point(unim->client_widget,
                                          GTK_WIDGET(native),
                                          &p_in, &p_out)) {
                /* native→surface 오프셋 (CSD 장식/그림자, 논리 픽셀) */
                double surface_tx, surface_ty;
                gtk_native_get_surface_transform(native, &surface_tx, &surface_ty);

#ifdef GDK_WINDOWING_X11
                GdkSurface *surface = gtk_native_get_surface(native);
                if (surface && GDK_IS_X11_SURFACE(surface)) {
                    /* scale_factor: 논리→물리 픽셀 배율 (HiDPI/fractional 환경) */
                    gint scale = gdk_surface_get_scale_factor(surface);
                    if (scale < 1) scale = 1;

                    /* 논리 좌표를 물리 픽셀로 변환 */
                    popup_x = (gint)((p_out.x + surface_tx) * scale);
                    popup_y = (gint)((p_out.y + surface_ty) * scale);

                    /* X11 surface 원점을 framebuffer 절대 좌표로 변환 (이미 물리 픽셀) */
                    Display *xdisplay = gdk_x11_display_get_xdisplay(
                        gdk_surface_get_display(surface));
                    Window xwindow = gdk_x11_surface_get_xid(surface);
                    gint abs_x = 0, abs_y = 0;
                    Window child_return;
                    XTranslateCoordinates(xdisplay, xwindow,
                        DefaultRootWindow(xdisplay),
                        0, 0, &abs_x, &abs_y, &child_return);

                    popup_x += abs_x;
                    popup_y += abs_y;
                } else {
                    /* non-X11 fallback: 단순 논리 좌표 합산 */
                    popup_x = (gint)(p_out.x + surface_tx);
                    popup_y = (gint)(p_out.y + surface_ty);
                }
#else
                /* non-X11 build: 단순 논리 좌표 합산 */
                popup_x = (gint)(p_out.x + surface_tx);
                popup_y = (gint)(p_out.y + surface_ty);
#endif
            }
        }
    }

    *out_x = popup_x;
    *out_y = popup_y;
}

static gboolean
unim_im_context_filter_keypress(GtkIMContext *context, GdkEvent *event)
{
    UnimIMContext *unim = UNIM_IM_CONTEXT(context);

    if (!unim->dbus_ctx) {
        UNIM_DEBUG("DBus 컨텍스트 없음, 키 무시");
        return FALSE;
    }

    /* 키 이벤트 타입 확인 (GDK4 방식) */
    GdkEventType event_type = gdk_event_get_event_type(event);
    if (event_type != GDK_KEY_PRESS && event_type != GDK_KEY_RELEASE) {
        return FALSE;
    }

    /* Release 이벤트는 일단 무시 */
    if (event_type == GDK_KEY_RELEASE) {
        return FALSE;
    }

    /* AutoTypeFix 자가 주입 BackSpace 패스스루 */
    {
        guint af_keyval = gdk_key_event_get_keyval(event);
        if (unim->autofix_stale_bs > 0 && unim->autofix_bs_pending == 0) {
            if (g_get_monotonic_time() > unim->autofix_stale_until) {
                unim->autofix_stale_bs = 0;
            } else if (af_keyval == GDK_KEY_BackSpace) {
                unim->autofix_stale_bs--;
                UNIM_DEBUG("AutoTypeFix stale self-BackSpace 삼킴 (남은=%u)", unim->autofix_stale_bs);
                return TRUE; /* 취소된 교체의 삭제가 뒤늦게 일어나면 안 된다 */
            }
        }
        if (af_keyval == GDK_KEY_BackSpace && unim->autofix_bs_pending > 0) {
            unim->autofix_bs_pending--;
            UNIM_DEBUG("AutoTypeFix self-BackSpace 패스스루 (남은=%u)",
                       unim->autofix_bs_pending);
            if (unim->autofix_bs_pending == 0) {
                /* 마지막 BackSpace → idle에서 지연 commit */
                /* source id 를 보관한다: 콜백 전에 컨텍스트가 파괴되면 dispose/finalize 가 제거한다(UAF 방지). */
                if (unim->autofix_idle_id == 0)
                    unim->autofix_idle_id = g_idle_add(autofix_deferred_commit_cb, unim);
            }
            return FALSE; /* 앱이 BackSpace 처리 */
        }
    }

    /* 교체 체인 중 사용자 키는 보류한다(autofix_held_keys 주석). 단축키 조합은 순서가 문제 되지
     * 않으므로 그대로 둔다. 다만 Ctrl 을 떼기를 기다리는 되돌리기 중이면 Ctrl+Z 의 반복은 삼키고
     * (앱의 실행 취소가 돌면 지울 글이 달라진다), 다른 단축키가 오면 되돌리기를 포기한다. */
    if (unim->autofix_inject_id != 0 && unim->autofix_undo_preedit) {
        guint kv = gdk_key_event_get_keyval(event);
        guint cmd = gdk_event_get_modifier_state(event) & (GDK_SHIFT_MASK | GDK_CONTROL_MASK | GDK_ALT_MASK | GDK_SUPER_MASK);
        if (cmd == GDK_CONTROL_MASK && (kv == GDK_KEY_z || kv == GDK_KEY_Z))
            return TRUE;
        if ((cmd & ~GDK_SHIFT_MASK) && !(kv >= GDK_KEY_Shift_L && kv <= GDK_KEY_Hyper_R))
            autofix_abandon(unim);
    }
    if (unim_autofix_busy(unim)
        && !(gdk_event_get_modifier_state(event) & (GDK_CONTROL_MASK | GDK_ALT_MASK | GDK_SUPER_MASK))
        && (!unim->autofix_held_keys || unim->autofix_inject_id != 0
            || unim->autofix_held_keys->len < UNIM_AUTOFIX_HELD_MAX)) {
        unim_autofix_hold(unim, gdk_event_ref(event));
        UNIM_DEBUG("AutoTypeFix 교체 중 키 보류 (보류=%u)", unim->autofix_held_keys->len);
        /* 신호 대기로 보류했으면 신호가 끝내 안 와도 마감 뒤 다시 보내도록 예약한다. */
        unim_autofix_replay_schedule(unim);
        return TRUE;
    }

    /* 매 키 입력 전 surrounding text 갱신 (TypeFIX 등에 필요) */
    {
        gboolean handled = FALSE;
        g_signal_emit_by_name(context, "retrieve-surrounding", &handled);
    }

    unim->autofix_last_key = g_get_monotonic_time();

    /* 키 정보 추출 (GDK 4.4+ 접근자) */
#if GTK_CHECK_VERSION(4, 4, 0)
    guint keyval = gdk_key_event_get_keyval(event);
    guint keycode = gdk_key_event_get_keycode(event);
    GdkModifierType state = gdk_event_get_modifier_state(event);
#else
    guint keyval = 0;
    guint keycode = 0;
    GdkModifierType state = 0;
    g_warning("GTK version too old for key event accessors");
#endif

    /* 수정자 키만 눌린 경우 바이패스 (preedit에 영향 없이 앱으로 전달) */
    /* bare Alt_R 은 스킵하지 않는다 — 토글 여부는 데몬 toggle_keys 가 판정(§3.4). ISO_Level3_Shift(AltGr)는 유지. */
    if (keyval == GDK_KEY_Shift_L || keyval == GDK_KEY_Shift_R ||
        keyval == GDK_KEY_Control_L || keyval == GDK_KEY_Control_R ||
        keyval == GDK_KEY_Alt_L ||
        keyval == GDK_KEY_Super_L || keyval == GDK_KEY_Super_R ||
        keyval == GDK_KEY_Meta_L || keyval == GDK_KEY_Meta_R ||
        keyval == GDK_KEY_Hyper_L || keyval == GDK_KEY_Hyper_R ||
        keyval == GDK_KEY_Caps_Lock || keyval == GDK_KEY_Num_Lock ||
        keyval == GDK_KEY_Scroll_Lock ||
        keyval == GDK_KEY_ISO_Level3_Shift) {
        return FALSE;
    }

    /* 수정자 상태 변환 - DBus 호출용 비트필드.
     * ATF 핫키 판정에서도 쓰므로 한자/바이패스 분기보다 앞에서 계산한다. */
    guint mod_state = 0;
    if (state & GDK_SHIFT_MASK) mod_state |= (1 << 0);
    if (state & GDK_CONTROL_MASK) mod_state |= (1 << 2);
    if (state & GDK_ALT_MASK) mod_state |= (1 << 3);
    if (state & GDK_SUPER_MASK) mod_state |= (1 << 6);  /* Super = Mod4 — 엔진 from_x11_mask 비트 정렬 */
    if (state & GDK_LOCK_MASK) mod_state |= (1 << 1);
    /* NumLock = Mod2 (키패드 자판). GTK4 는 이벤트 상태에서 이 비트를 뺀다. */
    {
        GdkDevice *device = gdk_event_get_device(event);
        if (device && gdk_device_get_num_lock_state(device)) mod_state |= (1 << 4);
    }

    /* AutoTypeFix 토글 핫키 — 데몬으로 반드시 전달한다.
     *
     * 한자 키 검사와 아래 F키 바이패스보다 **앞**에 있어야 한다:
     *   - 한자 검사는 keyval 만 보고 수정자를 무시하므로, 기본 hanja_keys 에
     *     F9 가 있으면 Shift+F9 를 한자 분기가 가로챈다.
     *   - ATF 토글은 idle(비조합) 상태에서 누르는 것이 정상 사용이라, F키
     *     바이패스에 걸리면 영영 데몬에 도달하지 못한다.
     * 엔진 press_key 도 ATF 핫키를 한자키보다 먼저 검사하므로 순서가 일치한다.
     *
     * 여기서는 매칭 판정만 하고 실제 토글은 데몬이 수행한다 (프런트는 전달만). */
    gboolean is_atf_hotkey =
        unim_is_atf_hotkey(unim, keyval, mod_state & UNIM_HOTKEY_MOD_MASK);
    if (is_atf_hotkey) {
        UNIM_DEBUG("ATF 토글 핫키 일치 — 바이패스 없이 데몬 전달");
    }

    /* 한자 키 처리 (설정 기반) */
    gboolean is_hanja = FALSE;
    for (gsize i = 0; !is_atf_hotkey && i < unim->n_hanja_keysyms; i++) {
        if (keyval == unim->hanja_keysyms[i]) {
            is_hanja = TRUE;
            break;
        }
    }
    if (is_hanja) {
        gchar *target = NULL;
        UnimHanjaCandidate *candidates = NULL;
        gsize count = 0;

        /* 선택을 숨기는 위젯(GtkText·GtkTextView 가 아닌 것 — GtkDrawingArea 등)이면
         * 앱이 보고한 surrounding 의 선택 여부를 믿을 수 없다. 다음 한자키 한 번의
         * 대상③ 을 막는다(v1.6 승인 6). */
        if (!unim->client_widget
            || !(GTK_IS_TEXT(unim->client_widget) || GTK_IS_TEXT_VIEW(unim->client_widget))) {
            unim_dbus_surrounding_hint(unim->dbus_ctx, UNIM_HINT_SELECTION_UNKNOWN, 0, 0);
            UNIM_DEBUG("선택 불명 힌트: 위젯 종류 비지원(hint=unknown)");
        }

        /* Standalone — unim-dbus RPC 호출 → unim-gui-gtk 가 팝업 전담 */
        if (unim_dbus_get_hanja_candidates(unim->dbus_ctx, &target, &candidates, &count)) {
            if (count > 0) {
                /* 후보 즉시 해제 (Standalone 모드: IM 모듈이 직접 표시 안 함) */
                unim_hanja_candidates_free(candidates, count);
                /* 팝업이 떠 있는 동안 Esc·방향키·Enter·Backspace 가 앱으로 새지 않게
                 * 한다(idle 우회 차단 — Backspace 가 앱 선택을 지우던 결함). 해제는
                 * HidePopup 시그널(on_hide_popup). */
                unim->popup_active = TRUE;
                UNIM_DEBUG("한자 후보 %zu개 — Standalone popup 위임", count);
            } else {
                /* 한자 후보 없음 → 특수문자 후보 확인 */
                UNIM_DEBUG("한자 후보 없음, 특수문자 확인...");
                if (candidates) {
                    unim_hanja_candidates_free(candidates, count);
                }
                g_free(target);
                target = NULL;

                /* 특수문자 후보 조회 */
                gchar *sp_target = NULL;
                gchar **sp_chars = NULL;
                gsize sp_count = 0;
                gchar *sp_top_row = NULL;

                if (unim_dbus_get_special_char_candidates(unim->dbus_ctx,
                        &sp_target, &sp_chars, &sp_count, &sp_top_row) && sp_count > 0) {
                    /* 후보 즉시 해제 (Standalone popup 위임) */
                    unim_special_chars_free(sp_chars, sp_count);
                    unim->popup_active = TRUE;   /* 한자 팝업과 동일 — HidePopup 에서 해제 */
                    UNIM_DEBUG("특수문자 후보 %zu개 — Standalone popup 위임", sp_count);
                } else {
                    UNIM_DEBUG("특수문자 후보도 없음 → idle Hanja: emoji 트리거 위임");
                    if (sp_chars) {
                        unim_special_chars_free(sp_chars, sp_count);
                    }
                    /* idle (preedit/조합 비어있음) → 엔진의 dual-purpose
                     * Hanja 분기가 emoji popup 트리거. ShowEmojiPopupV2
                     * signal handler 가 popup_active 마킹. */
                    UnimDbusKeyResult emoji_result = {0};
                    guint evdev = (keycode > 8) ? (keycode - 8) : 0;
                    if (unim_dbus_process_key(unim->dbus_ctx,
                                              keyval,
                                              evdev,
                                              state,
                                              &emoji_result)) {
                        if (emoji_result.preedit) {
                            unim_emit_preedit(unim, emoji_result.preedit);
                        }
                        if (emoji_result.commit
                            && strlen(emoji_result.commit) > 0) {
                            g_signal_emit_by_name(context, "commit",
                                                  emoji_result.commit);
                        }
                        g_free(emoji_result.preedit);
                        g_free(emoji_result.commit);
                    }
                }
                g_free(sp_target);
                g_free(sp_top_row);
                return TRUE;
            }
        }
        g_free(target);
        return TRUE;
    }

    /* GDK keycode = X11 keycode = evdev + 8 */
    guint evdev_code = (keycode > 8) ? (keycode - 8) : 0;
    
    /* 디버그 로그 (바이패스 전) — 민감 필드에선 keyval(해석된 키심) 마스킹으로 평문 잔류 방지. */
    {
        char kb[16], eb[16];
        UNIM_DEBUG("키 입력: keyval=%s, evdev=%s, state=0x%x, composing=%d",
                   unim_is_sensitive(unim) ? "***" : unim_key_for_log(keyval, kb),
                   unim_evdev_for_log(evdev_code, eb), (guint)state,
                   unim_dbus_is_composing(unim->dbus_ctx));
    }

    /* 조합 중이 아닌 경우, 특수키는 IM에서 처리하지 않고 앱으로 직접 전달 */
    /* (블랙리스트 방식: GTK3과 동일)
     * 단 emoji popup 등 idle 트리거 popup 가시 중엔 우회 차단 — 그렇지 않으면
     * 화살표/Esc/Home/End/PgUp/PgDn 이 popup 으로 가지 않고 앱에 전달된다.
     * ATF 토글 핫키(Shift+F9 등)도 우회 대상에서 제외 — idle 에서 누르는 것이
     * 정상 사용이라 여기서 걸리면 데몬에 영영 도달하지 못한다. */
    gboolean at_fix = FALSE;
    if (!is_atf_hotkey && !unim_dbus_is_composing(unim->dbus_ctx) && !unim->popup_active) {
        /* 기능키 (F1~F12, 단 F9은 한자키로 위에서 처리됨) */
        if (keyval >= GDK_KEY_F1 && keyval <= GDK_KEY_F12) {
            return FALSE;
        }
        /* 방향키 */
        if (keyval >= GDK_KEY_Left && keyval <= GDK_KEY_Down) {
            unim->autofix_fixed_chars = 0;
            unim_dbus_bypass_key_hint(unim->dbus_ctx, keyval, mod_state);
            return FALSE;
        }
        /* 네비게이션 키 */
        if (keyval == GDK_KEY_Home || keyval == GDK_KEY_End ||
            keyval == GDK_KEY_Page_Up || keyval == GDK_KEY_Page_Down ||
            keyval == GDK_KEY_Insert || keyval == GDK_KEY_Delete) {
            unim->autofix_fixed_chars = 0;
            if (keyval != GDK_KEY_Insert) {
                unim_dbus_bypass_key_hint(unim->dbus_ctx, keyval, mod_state);
            }
            return FALSE;
        }
        /* Escape (조합 중이 아니면 앱으로) — 단, 음성 입력이 듣는 중이면 데몬에 보낸다:
         * 맨 Esc 는 음성 중지 키라 엔진이 소비한다(조합·팝업 없을 때만; 아니면 미소비로 돌아와
         * 종전대로 앱에 간다). 듣는 중이 아니면 종전과 똑같이 바이패스한다. */
        if (keyval == GDK_KEY_Escape && !unim_dbus_voice_active(unim->dbus_ctx)) {
            return FALSE;
        }
        /* 편집/제어 키: 조합 중이 아니면 IM 우회
         * (ghostty 등 일부 GTK4 앱은 filter_keypress가 FALSE라도
         *  DBus 라운드트립 후 전파가 끊김. Escape와 동일 패턴으로 조기 바이패스) */
        /* Shift 만 누른 BackSpace 는 데몬에 보낸다 — 상용구 되돌리기 키(Shift+Backspace)다.
         * 엔진이 소비하지 않으면 FALSE 로 돌아와 앱이 그대로 처리한다. */
        guint bs_mods = state & (GDK_SHIFT_MASK | GDK_CONTROL_MASK | GDK_ALT_MASK | GDK_SUPER_MASK);
        at_fix = keyval == GDK_KEY_BackSpace && bs_mods == 0
            && unim->autofix_fixed_chars > 0
            && unim->autofix_page_chars <= unim->autofix_fixed_chars;
        if (keyval == GDK_KEY_BackSpace && bs_mods == 0)
            unim->autofix_page_chars--;
        if (at_fix || (keyval == GDK_KEY_BackSpace && bs_mods == GDK_SHIFT_MASK)) {
            /* 아래 DBus 경로로 진행 */
        } else if (keyval == GDK_KEY_BackSpace ||
            keyval == GDK_KEY_Return ||
            keyval == GDK_KEY_KP_Enter ||
            keyval == GDK_KEY_ISO_Enter ||
            keyval == GDK_KEY_Tab ||
            keyval == GDK_KEY_ISO_Left_Tab ||
            keyval == GDK_KEY_KP_Tab) {
            /* 교정된 글을 지우거나 줄을 바꾸면 되돌릴 자리가 없다. */
            if (keyval != GDK_KEY_BackSpace || bs_mods != 0
                || unim->autofix_page_chars < unim->autofix_fixed_chars)
                unim->autofix_fixed_chars = 0;
            unim_dbus_bypass_key_hint(unim->dbus_ctx, keyval, mod_state);
            return FALSE;
        }
    }

    /* mod_state 는 ATF 핫키 판정 때문에 위(한자 분기 앞)에서 이미 계산했다 */


    g_clear_pointer(&unim->autofix_undo_preedit, g_free);
    if (!unim_is_sensitive(unim) && (mod_state & (1 << 2)) && (keyval == GDK_KEY_z || keyval == GDK_KEY_Z)) {
        unim->autofix_undo_preedit = unim_dbus_get_preedit(unim->dbus_ctx);
        if (!unim->autofix_undo_preedit)
            unim->autofix_undo_preedit = g_strdup("");
    }

    /* DBus를 통해 키 처리 */
    UnimDbusKeyResult result;
    unim->autofix_undoing = keyval == GDK_KEY_BackSpace || unim->autofix_undo_preedit != NULL;
    if (!unim_dbus_process_key(unim->dbus_ctx, keyval, evdev_code, mod_state, &result)) {
        UNIM_DEBUG("DBus 키 처리 실패");
        unim->autofix_undoing = FALSE;
        return FALSE;
    }

    UNIM_DEBUG("엔진 결과: consumed=%d, preedit=%s, commit=%s",
               result.consumed,
               unim_mask(unim, result.preedit),
               unim_mask(unim, result.commit));

    /* 데몬이 되돌리지 않은 BackSpace 다음부터는 다시 앱에 바로 넘긴다. */
    if (at_fix && !result.consumed)
        unim->autofix_fixed_chars = 0;

    /* 선택 영역 삭제 처리
     * commit 도 preedit 도 없는 "빈 소비 키"(팝업 열림·내비·Esc·한/영 전환 등)는
     * 아무것도 넣지 않으므로 선택을 지우지 않는다 — 그 상태로 지우면 취소해도
     * 원문이 사라지거나, 불일치 선택 + 한자키(소비, 팝업 없음)가 조용히 텍스트를
     * 지운다(HANJA_WORD_SPEC.md §4.5). */
    if (result.consumed &&
        ((result.commit && result.commit[0]) ||
         (result.preedit && result.preedit[0]))) {
        /* 최신 주변 텍스트 획득 요청 */
        gboolean handled = FALSE;
        g_signal_emit_by_name(context, "retrieve-surrounding", &handled);

        if (handled && unim->surrounding_text && unim->cursor_index != unim->selection_index) {
            int start_index = MIN(unim->cursor_index, unim->selection_index);
            int end_index = MAX(unim->cursor_index, unim->selection_index);
            
            /* 바이트 오프셋을 문자 오프셋으로 변환 */
            int start_char = g_utf8_pointer_to_offset(unim->surrounding_text, 
                                                       unim->surrounding_text + start_index);
            int end_char = g_utf8_pointer_to_offset(unim->surrounding_text, 
                                                     unim->surrounding_text + end_index);
            
            int offset = start_char - g_utf8_pointer_to_offset(unim->surrounding_text, 
                                                              unim->surrounding_text + unim->cursor_index);
            int len = end_char - start_char;

            UNIM_DEBUG("선택 영역 삭제: offset=%d, len=%d", offset, len);
            gtk_im_context_delete_surrounding(context, offset, len);
            
            /* 삭제 후 캐시 무효화 (다음 조작 시 갱신됨) */
            unim->cursor_index = unim->selection_index = start_index;
        }
    }

    /* 커밋 처리 */
    if (result.commit && strlen(result.commit) > 0) {
        unim->autofix_page_chars += g_utf8_strlen(result.commit, -1);
        UNIM_DEBUG("커밋: %s", unim_mask(unim, result.commit));
        g_signal_emit_by_name(context, "commit", result.commit);
    }

    /* preedit 전이는 헬퍼로 통일 (preedit-start/changed/end 자동 발사) */
    unim_emit_preedit(unim, result.preedit);

    /* 교체 프레임 응답이면 다음 키를 신호가 올 때까지(상한 25ms) 보류한다. */
    if (unim_autofix_x11() && result.consumed && (!result.commit || !result.commit[0])
        && (!result.preedit || !result.preedit[0])) {
        unim->autofix_expect_until = g_get_monotonic_time() + UNIM_AUTOFIX_EXPECT_US;
    }

    /* 메모리 해제 */
    g_free(result.preedit);
    g_free(result.commit);

    char keypad_char[2];
    if (!result.consumed && unim_keypad_char(keyval, mod_state, keypad_char)) {
        g_signal_emit_by_name(context, "commit", keypad_char);
        return TRUE;
    }

    return result.consumed;
}

static void
unim_im_context_focus_in(GtkIMContext *context)
{
    UnimIMContext *unim = UNIM_IM_CONTEXT(context);

    UNIM_DEBUG("focus_in 호출 (window_id: %s)", unim->window_id);

    if (unim->dbus_ctx) {
        unim_dbus_focus_in(unim->dbus_ctx, unim->window_id);
        /* 대상③ 능력 선언 — 교체 가능 + 선택 신뢰(set_surrounding_with_selection·위젯 종류 거름).
         * FocusIn 마다 보낸다(멱등). */
        unim_dbus_set_client_capabilities(unim->dbus_ctx,
            UNIM_CAP_REPLACE_SURROUNDING | UNIM_CAP_SELECTION_RELIABLE);

        /* 입력 필드 목적 감지 및 전송 — client_widget 유무와 무관하게 항상
         * 재확인·전송(구 결함: client_widget==NULL 시 스킵 → 이전 컨텍스트의
         * purpose 가 stale 로 잔존). */
        unim_update_content_purpose(unim, TRUE);
    }

    unim->is_focused = TRUE;
    unim->autofix_stale_bs = 0;
}

static void
unim_im_context_focus_out(GtkIMContext *context)
{
    UnimIMContext *unim = UNIM_IM_CONTEXT(context);
    gchar *commit = NULL;

    UNIM_DEBUG("focus_out 호출");

    /* XTest 폴백 교체 상태를 먼저 버린다(타이머·보류 키가 다른 창으로 새지 않게). */
    unim_autofix_cancel(unim);
    unim->autofix_fixed_chars = 0;

    /* 1. 조합 중인 글자를 커밋 */
    if (unim->dbus_ctx) {
        unim_dbus_focus_out(unim->dbus_ctx, &commit);

        /* 조합 중이던 문자 커밋 */
        if (commit && strlen(commit) > 0) {
            UNIM_DEBUG("focus_out 커밋: %s", unim_mask(unim, commit));
            g_signal_emit_by_name(context, "commit", commit);
        }
        g_free(commit);

        /* preedit 클리어 (focus_out 후 엔진 캐시 비움 → empty 전이) */
        unim_emit_preedit(unim, "");

        /* 필드 이탈 시 Normal 복귀 명시 전송 — 크로스앱/필드 간 purpose 누출
         * 차단(GNOME_EXT 트랙과 동일 규약). 이미 Normal 이면 생략(dedupe).
         * reset() 에서는 보내지 않는다 — reset 은 필드 내부 조합 취소라, 여기서
         * 도 Normal 로 되돌리면 비밀번호 필드 안에서 Escape 한 번에 차단이
         * 풀리는 회귀가 된다. */
        if (unim->content_purpose != 0) {
            unim->content_purpose = 0;
            unim_dbus_set_content_type(unim->dbus_ctx, 0);
            UNIM_DEBUG("content_type 전송: focus_out Normal 복귀");
        }
    }

    /* 방어: 포커스를 잃으면 팝업 세션도 끝난 것 — HidePopup 이 유실돼도 키 우회가 막히지 않게 */
    unim->popup_active = FALSE;
    unim->is_focused = FALSE;
}

static void
unim_im_context_do_reset(UnimIMContext *unim)
{
    GtkIMContext *context = GTK_IM_CONTEXT(unim);
    gchar *commit = NULL;

    UNIM_DEBUG("reset 호출");

    /* 마지막 키에서 오래 지난 reset 은 커서를 옮긴 것이다. 데몬의 SELF_RESET_WINDOW(400ms) 와 같다. */
    if (g_get_monotonic_time() - unim->autofix_last_key > 400 * 1000)
        unim->autofix_fixed_chars = 0;

    /* 진행 중인 XTest 교체 체인과 보류 키는 건드리지 않는다. 포커스는 그대로이고 이미 나간
     * 주입 BS 가 돌아오므로 체인을 끝까지 가게 둔다(버리면 새 커서 자리 글자를 지운다). */

    if (unim->dbus_ctx) {
        /* 1. 조합 중인 글자를 먼저 커밋 */
        unim_dbus_reset(unim->dbus_ctx, &commit);

        if (commit && strlen(commit) > 0) {
            UNIM_DEBUG("reset 커밋: %s", unim_mask(unim, commit));
            unim->autofix_page_chars += g_utf8_strlen(commit, -1);
            g_signal_emit_by_name(context, "commit", commit);
        }
        g_free(commit);

        /* preedit 클리어 (reset 후 엔진 비움 → empty 전이) */
        unim_emit_preedit(unim, "");
    }

}

static void
unim_im_context_reset(GtkIMContext *context)
{
    UnimIMContext *unim = UNIM_IM_CONTEXT(context);

    /* 되돌리기가 아직 아무것도 지우지 않았으면, 캐럿이 옮겨진 자리를 지우지 않게 포기한다. */
    if (unim->autofix_inject_id != 0 && unim->autofix_undo_preedit)
        autofix_abandon(unim);
    if (unim_autofix_chain_active(unim)) {
        /* BS 체인 중 데몬 reset 은 엔진 preedit 을 먼저 commit 해 BS 착지 전에 글이 들어간다.
         * 교체를 마친 뒤(지연 commit 콜백 이후) 수행한다. */
        unim->autofix_reset_pending = TRUE;
        UNIM_DEBUG("reset 미룸: AutoTypeFix 교체 체인 중");
        return;
    }
    if (unim_autofix_expecting(unim)) {
        /* 신호 대기 창을 끄고 늦게 오는 교체 신호 1건은 버린다. */
        unim->autofix_expect_until = 0;
        unim->autofix_drop_until = g_get_monotonic_time() + 100 * 1000;
    }
    unim_im_context_do_reset(unim);
}

static void
unim_im_context_get_preedit_string(GtkIMContext *context, char **str,
                                    PangoAttrList **attrs, int *cursor_pos)
{
    UnimIMContext *unim = UNIM_IM_CONTEXT(context);

    /* 위젯에 마지막으로 알린 preedit(last_preedit)을 돌려준다 — DBus 캐시가 아니다.
     * 캐시는 ProcessKeyEvent 응답 직후(commit 발사 전)에 이미 새 값으로 바뀐다.
     * GtkText 는 commit 처리 중에 레이아웃을 다시 만들며 이 함수를 부르는데, 그때
     * 새 캐시를 주면 위젯이 preedit-changed 로 받아 둔 옛 preedit 길이·커서와 어긋나
     * pango_layout_get_cursor_pos 범위 초과(Pango-CRITICAL)가 난다. preedit-changed
     * 를 쏘는 unim_emit_preedit 만 last_preedit 을 바꾸므로 둘은 항상 일치한다. */
    *str = g_strdup(unim->last_preedit ? unim->last_preedit : "");

    if (attrs) {
        *attrs = pango_attr_list_new();
        if (strlen(*str) > 0) {
            PangoAttribute *attr = pango_attr_underline_new(PANGO_UNDERLINE_SINGLE);
            attr->start_index = 0;
            attr->end_index = strlen(*str);
            pango_attr_list_insert(*attrs, attr);
        }
    }

    if (cursor_pos) {
        *cursor_pos = g_utf8_strlen(*str, -1);
    }
}

static void
unim_im_context_set_cursor_location(GtkIMContext *context, GdkRectangle *area)
{
    UnimIMContext *unim = UNIM_IM_CONTEXT(context);
    
    if (area) {
        unim->cursor_area = *area;

        /* 커서 위치를 데몬에 보고 (팝업 포지셔닝용) */
        if (unim->dbus_ctx) {
            gint abs_x, abs_y;
            calculate_popup_position(unim, &abs_x, &abs_y);
            /* abs_y는 cursor_area.y + height로 계산되므로, 원래 y를 복원 */
            abs_y -= area->height;
            unim_dbus_report_cursor_rect(unim->dbus_ctx,
                                          abs_x, abs_y,
                                          area->width, area->height);
        }
    }
}

static void
unim_im_context_set_client_widget(GtkIMContext *context, GtkWidget *widget)
{
    UnimIMContext *unim = UNIM_IM_CONTEXT(context);
    unim->client_widget = widget;
    UNIM_DEBUG("client_widget 설정: %p", (void*)widget);
}

static void
unim_im_context_set_surrounding(GtkIMContext *context, const char *text,
                                 int len, int cursor_index)
{
    unim_im_context_set_surrounding_with_selection(context, text, len, cursor_index, cursor_index);
}

static void
unim_im_context_set_surrounding_with_selection(GtkIMContext *context, const char *text,
                                                int len, int cursor_index, int selection_index)
{
    UnimIMContext *unim = UNIM_IM_CONTEXT(context);

    /* 비밀번호·PIN 칸의 주변 글은 평문이다 — 캐시하지도 세션 버스로 보내지도 않는다.
     * 빈 보고만 보내 데몬의 보고 수신 상태는 유지한다. */
    if (unim_is_sensitive(unim)) {
        text = "";
        len = 0;
        cursor_index = 0;
        selection_index = 0;
    }

    g_free(unim->surrounding_text);
    if (len < 0) {
        unim->surrounding_text = g_strdup(text);
    } else {
        unim->surrounding_text = g_strndup(text, len);
    }
    unim->cursor_index = cursor_index;
    unim->selection_index = selection_index;

    UNIM_DEBUG("surrounding 업데이트: cursor=%d, selection=%d, len=%s",
               cursor_index, selection_index, unim_mask(unim, unim->surrounding_text));

    /* Surrounding text를 DBus로 전달 */
    if (unim->dbus_ctx && unim->surrounding_text && !unim->suppress_surrounding_send) {
        /* 바이트 오프셋 → 문자 오프셋 변환 */
        guint cursor_char = (guint)g_utf8_pointer_to_offset(
            unim->surrounding_text, unim->surrounding_text + cursor_index);
        guint anchor_char = (guint)g_utf8_pointer_to_offset(
            unim->surrounding_text, unim->surrounding_text + selection_index);
        unim_dbus_set_surrounding_text(unim->dbus_ctx,
                                        unim->surrounding_text,
                                        cursor_char, anchor_char);
    }
}

/* GTK4 IM 모듈 엔트리 포인트 (GIO 모듈로 등록) */

G_MODULE_EXPORT void
g_io_module_load(GIOModule *module)
{
    unim_im_context_register_type(G_TYPE_MODULE(module));

    g_io_extension_point_implement(
        GTK_IM_MODULE_EXTENSION_POINT_NAME,
        UNIM_TYPE_IM_CONTEXT,
        UNIM_IM_CONTEXT_ID,
        10  /* priority */
    );
}

G_MODULE_EXPORT void
g_io_module_unload(GIOModule *module)
{
    /* 언로드 시 정리 */
}

G_MODULE_EXPORT char **
g_io_module_query(void)
{
    char *eps[] = {
        (char *)GTK_IM_MODULE_EXTENSION_POINT_NAME,
        NULL
    };
    return g_strdupv(eps);
}
