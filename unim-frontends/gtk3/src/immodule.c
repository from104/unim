/**
 * UNIM GTK3 Input Method Module
 *
 * GTK3 애플리케이션에서 한글 입력을 제공하는 IM 모듈입니다.
 * DBus를 통해 unim-daemon과 통신합니다.
 */

#include <gtk/gtk.h>
#include <gtk/gtkimmodule.h>
#include <gdk/gdkkeysyms.h>
#include <gio/gio.h>
#include <string.h>
#include <stdint.h>
#include <stdbool.h>

/* DBus 클라이언트 헤더 */
#include "unim_dbus_client.h"
#include "unim_surrounding_word.h"

/* X11 위치 계산을 위한 헤더 */
#ifdef GDK_WINDOWING_X11
#include <gdk/gdkx.h>
#include <X11/Xlib.h>
#include <X11/extensions/XTest.h>
#endif

/* Wayland 감지를 위한 헤더 */
#ifdef GDK_WINDOWING_WAYLAND
#include <gdk/gdkwayland.h>
#endif

/* 모듈 정보 */
#define UNIM_IM_CONTEXT_ID "unim"
#define UNIM_IM_CONTEXT_NAME "UNIM 한글 입력기"

/* 타입 정의 */
#define UNIM_TYPE_IM_CONTEXT (unim_im_context_get_type())
#define UNIM_IM_CONTEXT(obj) \
    (G_TYPE_CHECK_INSTANCE_CAST((obj), UNIM_TYPE_IM_CONTEXT, UnimIMContext))
#define UNIM_IM_CONTEXT_CLASS(klass) \
    (G_TYPE_CHECK_CLASS_CAST((klass), UNIM_TYPE_IM_CONTEXT, UnimIMContextClass))
#define UNIM_IS_IM_CONTEXT(obj) \
    (G_TYPE_CHECK_INSTANCE_TYPE((obj), UNIM_TYPE_IM_CONTEXT))

typedef struct _UnimIMContext UnimIMContext;
typedef struct _UnimIMContextClass UnimIMContextClass;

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
    GdkWindow *client_window;
    gchar *window_id;           /* 창 식별자 */

    /* 주변 텍스트 정보 캐시 */
    gchar *surrounding_text;
    gint cursor_index;    /* 바이트 오프셋 */
    gint selection_index; /* 바이트 오프셋 */

    /* 현재 입력 필드 목적 (focus 시 갱신). 1=Password, 2=Pin 이면 dev 로그의
     * 내용 필드(keyval·commit·preedit·surrounding)를 "***"로 마스킹해 평문 잔류 방지. */
    guint content_purpose;

    GdkRectangle cursor_area;           /* 커서 위치 */

    /* 한자/특수문자 키 설정 캐시 */
    guint *hanja_keysyms;              /* 설정 기반 한자키 keysym 배열 */
    gsize n_hanja_keysyms;             /* 배열 크기 */

    /* AutoTypeFix 토글 핫키 캐시 (enabled/forward/reverse 3목록 합집합).
     * 프런트는 "데몬으로 보낼지" 만 판정하고 실제 토글은 데몬이 수행하므로
     * 종류별로 나눌 필요가 없다. */
    UnimAtfHotkey *atf_hotkeys;
    gsize n_atf_hotkeys;

    /* 마지막으로 emit한 preedit (preedit-start/end 자동 발사용).
     * GTK4와 동일 패턴 — preedit-end 누락 시 ghostty 등에서 키 잠금 발생 */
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
    GQueue *autofix_queued;          /* 체인 중 도착한 교체 요청(UnimAutofixReq), 체인 뒤에 순서대로 적용 */

    /* 데몬 popup 세션 활성 여부 (Show*Popup* 시그널 → TRUE, HidePopup → FALSE).
     * Emoji popup 은 idle 트리거라 is_composing=FALSE 인데, 그러면 nav 키가
     * IM 우회 (앱 전달) 되어 popup 조작 불가. popup 가시 중엔 우회 차단. */
    gboolean popup_active;

    /* ReplaceSurroundingText 검증용 retrieve-surrounding 중에는 set_surrounding 이
     * 데몬으로 SetSurroundingText 를 보내지 않는다(검증 조회가 엔진 상태를 바꾸지 않게). */
    gboolean suppress_surrounding_send;
};

struct _UnimIMContextClass {
    GtkIMContextClass parent_class;
};

/* 함수 선언 */
static void unim_im_context_class_init(UnimIMContextClass *klass);
static void unim_im_context_init(UnimIMContext *context);
static void unim_im_context_finalize(GObject *obj);

static gboolean unim_im_context_filter_keypress(GtkIMContext *context, GdkEventKey *event);
static void unim_im_context_focus_in(GtkIMContext *context);
static void unim_im_context_focus_out(GtkIMContext *context);
static void unim_im_context_reset(GtkIMContext *context);
static void unim_im_context_set_client_window(GtkIMContext *context, GdkWindow *window);
static void unim_im_context_get_preedit_string(GtkIMContext *context, gchar **str,
                                                PangoAttrList **attrs, gint *cursor_pos);
static void unim_im_context_set_cursor_location(GtkIMContext *context, GdkRectangle *area);
static void unim_im_context_set_surrounding(GtkIMContext *context, const gchar *text,
                                             gint len, gint cursor_index);

/* content_purpose(GtkInputPurpose→UNIM 변환) 판정·전송 헬퍼 — focus_in 과
 * notify::input-purpose/input-hints 핸들러가 공유한다(mid-focus 갱신, 감사 결함3). */
static GtkInputPurpose unim_resolve_input_purpose(UnimIMContext *unim);
static void unim_update_content_purpose(UnimIMContext *unim, GtkInputPurpose gtk_purpose,
                                        gboolean force);
static void on_notify_input_purpose(GObject *object, GParamSpec *pspec, gpointer user_data);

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
    unim_log_message("GTK3_IM", fmt, ##__VA_ARGS__)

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
            unim_log_message("GTK3_IM", "디버그 모드 활성화 (UNIM_DEVELOP=1)");
        }
        unim_debug_checked = TRUE;
    }
}


/* GType 등록 */
G_DEFINE_DYNAMIC_TYPE(UnimIMContext, unim_im_context, GTK_TYPE_IM_CONTEXT)

static void
unim_im_context_class_init(UnimIMContextClass *klass)
{
    GObjectClass *object_class = G_OBJECT_CLASS(klass);
    GtkIMContextClass *im_class = GTK_IM_CONTEXT_CLASS(klass);

    object_class->finalize = unim_im_context_finalize;

    im_class->filter_keypress = unim_im_context_filter_keypress;
    im_class->focus_in = unim_im_context_focus_in;
    im_class->focus_out = unim_im_context_focus_out;
    im_class->reset = unim_im_context_reset;
    im_class->set_client_window = unim_im_context_set_client_window;
    im_class->get_preedit_string = unim_im_context_get_preedit_string;
    im_class->set_cursor_location = unim_im_context_set_cursor_location;
    im_class->set_surrounding = unim_im_context_set_surrounding;
}

static void
unim_im_context_class_finalize(UnimIMContextClass *klass)
{
    /* 정리 작업 */
}

/* preedit 전이를 GTK IM 프로토콜에 맞춰 안전하게 emit.
 *   "" → "" : 시그널 없음
 *   "" → "X": preedit-start + preedit-changed
 *   "X" → "Y": preedit-changed
 *   "X" → "" : preedit-changed + preedit-end
 * preedit-end를 빠뜨리면 ghostty 등 일부 앱이 IM 활성 상태로 잠겨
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
        unim->autofix_held_keys = g_ptr_array_new_with_free_func((GDestroyNotify)gdk_event_free);
    g_ptr_array_add(unim->autofix_held_keys, ev_ref);
}

/* 엔진이 소비하지 않은 보류 키를 앱에 넘긴다. 원래 이벤트는 이미 IM 이 삼켰으므로 글자는
 * commit 으로, 글자가 아닌 키(Enter·방향키 등)는 XTest 로 다시 넣는다(이 경로 자체가 X11 전용). */
static void
unim_autofix_deliver_unconsumed(UnimIMContext *unim, GdkEvent *ev)
{
    guint kv = ((GdkEventKey *)ev)->keyval;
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
        guint kc = ((GdkEventKey *)ev)->hardware_keycode;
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
    if (!unim_im_context_filter_keypress(GTK_IM_CONTEXT(unim), (GdkEventKey *)ev))
        unim_autofix_deliver_unconsumed(unim, ev);
    gdk_event_free(ev);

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
        if (unim->dbus_ctx && unim_dbus_is_composing(unim->dbus_ctx)) {
            gchar *shown = unim_dbus_get_preedit(unim->dbus_ctx);
            if (shown && shown[0] != '\0' && g_str_has_prefix(text, shown)) {
                unim_dbus_set_preedit_cache(unim->dbus_ctx, "");
                unim_emit_preedit(unim, "");
            }
            g_free(shown);
        }
        g_signal_emit_by_name(context, "commit", text);
    }
}

/* client_window 에서 위젯을 역추적한다(없으면 NULL). */
static GtkWidget *
unim_lookup_client_widget(UnimIMContext *unim)
{
    GtkWidget *widget = NULL;
    if (unim && unim->client_window) {
        gdk_window_get_user_data(unim->client_window, (gpointer *)&widget);
    }
    if (widget && !GTK_IS_WIDGET(widget)) widget = NULL;
    return widget;
}

/* 위젯(GtkEditable·GtkTextView)에 직접 물어 선택이 있는지 본다.
 * 위젯 종류를 모르면 FALSE (GTK3 의 get_surrounding 은 anchor 를 주지 않는다). */
static gboolean
unim_widget_has_selection(UnimIMContext *unim)
{
    GtkWidget *widget = unim_lookup_client_widget(unim);
    if (!widget) return FALSE;
    if (GTK_IS_EDITABLE(widget)) {
        return gtk_editable_get_selection_bounds(GTK_EDITABLE(widget), NULL, NULL);
    }
    if (GTK_IS_TEXT_VIEW(widget)) {
        GtkTextBuffer *buf = gtk_text_view_get_buffer(GTK_TEXT_VIEW(widget));
        return gtk_text_buffer_get_has_selection(buf);
    }
    return FALSE;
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
    *anchor_byte = unim->cursor_index;                  /* GTK3: 선택은 위젯에서 직접 판정 */
    *has_selection = unim_widget_has_selection(unim);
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

    if (commit_text && commit_text[0] != '\0') {
        g_signal_emit_by_name(context, "commit", commit_text);
    }

    if (preedit_text && preedit_text[0] != '\0') {
        unim_dbus_set_preedit_cache(unim->dbus_ctx, preedit_text);
        unim_emit_preedit(unim, preedit_text);
    } else {
        unim_emit_preedit(unim, "");
    }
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
    context->window_id = g_strdup_printf("%s:gtk3-ctx-%p",
        prgname ? prgname : "unknown", (void*)context);

    /* DBus 클라이언트 생성 (window_id 포함) */
    context->dbus_ctx = unim_dbus_context_new("gtk3-unim", context->window_id);

    /* AutoTypeFix / CommitText 시그널 콜백 등록 */
    if (context->dbus_ctx) {
        unim_dbus_set_auto_typefix_callback(context->dbus_ctx, on_auto_typefix, context);
        unim_dbus_set_commit_text_callback(context->dbus_ctx, on_commit_text, context);
        unim_dbus_set_replace_surrounding_callback(context->dbus_ctx, on_replace_surrounding, context);
    }
    context->is_focused = FALSE;
    context->client_window = NULL;
    context->surrounding_text = NULL;
    context->cursor_index = 0;
    context->selection_index = 0;
    context->last_preedit = g_strdup("");
    memset(&context->cursor_area, 0, sizeof(GdkRectangle));

    /* mid-focus content_purpose 갱신 (감사 결함3) — 포커스를 유지한 채 위젯이
     * input-purpose/input-hints 를 바꾸는 경우(예: 회원가입 폼에서 이메일→비밀번호
     * 필드로 위젯 재활용, EchoMode 런타임 전환 등) focus_in 만으로는 못 잡는다.
     * GtkIMContext 자신의 프로퍼티 변경 알림을 구독해 재판정한다. */
    g_signal_connect(context, "notify::input-purpose",
                      G_CALLBACK(on_notify_input_purpose), context);
    g_signal_connect(context, "notify::input-hints",
                      G_CALLBACK(on_notify_input_purpose), context);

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

static void
unim_im_context_finalize(GObject *obj)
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

    G_OBJECT_CLASS(unim_im_context_parent_class)->finalize(obj);
}

/* 위젯의 선택 문자열이 surrounding 의 [lo,hi) 부분 문자열과 같은지 검증한다.
 * surrounding 기준(줄 단위·전체)이 위젯 구현마다 달라도 안전하게 하는 관문. */
static gboolean
unim_selection_matches_surrounding(const gchar *text, glong lo, glong hi,
                                   const gchar *widget_sel)
{
    glong len_chars = g_utf8_strlen(text, -1);
    if (!widget_sel || lo < 0 || hi < lo || hi > len_chars) return FALSE;

    gchar *sub = g_utf8_substring(text, lo, hi);
    gboolean same = g_strcmp0(sub, widget_sel) == 0;
    g_free(sub);
    return same;
}

/* 한자키 직전 — 앱의 선택(anchor)을 데몬 엔진에 복원한다.
 *
 * GTK3 의 set_surrounding 은 anchor 를 모르므로(cursor 만 있음) 그대로 두면
 * 엔진은 선택 없음으로 보고 idle 한자키가 이모지로 간다(HANJA_WORD_SPEC §2.10).
 * 그래서 한자키 처리 직전에 위젯(GtkEditable·GtkTextView)에 직접 묻는다.
 *  - 위젯이 선택 없음이라고 답하면 아무것도 보내지 않는다(신뢰 — 엔진은 선택 없음으로 안다).
 *  - 선택이 있고 surrounding 과 맞으면 SetSurroundingText 를 **동기**로 보낸다
 *    (이후 호출보다 먼저 엔진에 반영되도록, §2.4.5).
 *  - 그 밖의 모든 경우(위젯을 모르거나 다른 종류, 불일치, 여러 줄, 송신 실패)는
 *    선택 여부를 알 수 없으므로 SurroundingHint(SELECTION_UNKNOWN)을 보내 다음 한자키 한 번의
 *    대상③ 을 막는다(v1.6 — 클립보드 선택 추정 폴백은 퇴역).
 *
 * unim->selection_index 는 바꾸지 않는다 — 확정 때의 선택 삭제 경로(CommitText
 * 처리부)가 이 복원값으로 잘못 작동하는 것을 막는다. 로그에는 길이만 남긴다. */
static void
unim_push_selection_for_hanja(UnimIMContext *unim)
{
    const char *how = "none";
    const char *reason = "";
    glong sel_len = 0;
    glong cursor_char = 0, anchor_char = 0;
    gboolean found = FALSE;
    gboolean trusted_none = FALSE;   /* 위젯이 "선택 없음"이라고 직접 답함 */

    if (!unim || !unim->dbus_ctx || !unim->surrounding_text) return;
    if (unim_is_sensitive(unim)) return;     /* 비밀번호·PIN: 선택을 읽지도 보내지도 않는다 */

    const gchar *text = unim->surrounding_text;
    gsize text_bytes = strlen(text);
    if (unim->cursor_index < 0 || (gsize)unim->cursor_index > text_bytes ||
        !g_utf8_validate(text, -1, NULL)) {
        unim_dbus_surrounding_hint(unim->dbus_ctx, UNIM_HINT_SELECTION_UNKNOWN, 0, 0);
        UNIM_DEBUG("선택 복원: how=none, reason=bad-surrounding, sel=0자, hint=unknown");
        return;
    }
    cursor_char = g_utf8_pointer_to_offset(text, text + unim->cursor_index);

    GtkWidget *widget = unim_lookup_client_widget(unim);

    if (widget && GTK_IS_EDITABLE(widget)) {
        /* 1-a) GtkEntry 등 */
        gint s = 0, e = 0;
        if (!gtk_editable_get_selection_bounds(GTK_EDITABLE(widget), &s, &e)) {
            reason = "no-selection";
            trusted_none = TRUE;
        } else if (cursor_char != s && cursor_char != e) {
            reason = "cursor-mismatch";
        } else {
            gchar *chars = gtk_editable_get_chars(GTK_EDITABLE(widget), s, e);
            anchor_char = (cursor_char == s) ? e : s;
            if (unim_selection_matches_surrounding(text, MIN(s, e), MAX(s, e), chars)) {
                found = TRUE;
                how = "entry";
                reason = "ok";
            } else {
                reason = "mismatch";
            }
            g_free(chars);
        }
    } else if (widget && GTK_IS_TEXT_VIEW(widget)) {
        /* 1-b) GtkTextView — retrieve-surrounding 은 현재 줄만 보낸다 */
        GtkTextBuffer *buf = gtk_text_view_get_buffer(GTK_TEXT_VIEW(widget));
        GtkTextIter si, ei, ins, bound;
        if (!gtk_text_buffer_get_selection_bounds(buf, &si, &ei)) {
            reason = "no-selection";
            trusted_none = TRUE;
        } else {
            gtk_text_buffer_get_iter_at_mark(buf, &ins, gtk_text_buffer_get_insert(buf));
            gtk_text_buffer_get_iter_at_mark(buf, &bound,
                                             gtk_text_buffer_get_selection_bound(buf));
            if (gtk_text_iter_get_line(&ins) != gtk_text_iter_get_line(&bound)) {
                reason = "multiline";
            } else if (cursor_char != gtk_text_iter_get_line_offset(&ins)) {
                reason = "cursor-mismatch";
            } else {
                gchar *chars = gtk_text_iter_get_slice(&si, &ei);
                anchor_char = gtk_text_iter_get_line_offset(&bound);
                if (unim_selection_matches_surrounding(text, MIN(cursor_char, anchor_char),
                                                       MAX(cursor_char, anchor_char), chars)) {
                    found = TRUE;
                    how = "textview";
                    reason = "ok";
                } else {
                    reason = "mismatch";
                }
                g_free(chars);
            }
        }
    } else {
        /* 그 밖의 위젯 — 직접 조회할 수 없다. 선택 불명(선택 클립보드로 추정하지 않는다) */
        reason = widget ? "unsupported-widget" : "no-widget";
    }

    if (found) {
        sel_len = ABS(cursor_char - anchor_char);
        if (!unim_dbus_set_surrounding_text_sync(unim->dbus_ctx, text,
                                                 (guint)cursor_char, (guint)anchor_char)) {
            reason = "send-failed";
            how = "none";
            sel_len = 0;
        }
    }

    if (!found && !trusted_none) {
        unim_dbus_surrounding_hint(unim->dbus_ctx, UNIM_HINT_SELECTION_UNKNOWN, 0, 0);
        UNIM_DEBUG("선택 복원: how=%s, reason=%s, sel=%ld자, hint=unknown", how, reason, sel_len);
        return;
    }

    UNIM_DEBUG("선택 복원: how=%s, reason=%s, sel=%ld자", how, reason, sel_len);
}

static gboolean
unim_im_context_filter_keypress(GtkIMContext *context, GdkEventKey *event)
{
    UnimIMContext *unim = UNIM_IM_CONTEXT(context);

    if (!unim->dbus_ctx) {
        UNIM_DEBUG("DBus 컨텍스트 없음, 키 무시");
        return FALSE;
    }

    /* 키 릴리스는 무시 */
    if (event->type != GDK_KEY_PRESS) {
        return FALSE;
    }

    /* AutoTypeFix 자가 주입 BackSpace 패스스루 */
    if (unim->autofix_stale_bs > 0 && unim->autofix_bs_pending == 0) {
        if (g_get_monotonic_time() > unim->autofix_stale_until) {
            unim->autofix_stale_bs = 0;
        } else if (event->keyval == GDK_KEY_BackSpace) {
            unim->autofix_stale_bs--;
            UNIM_DEBUG("AutoTypeFix stale self-BackSpace 삼킴 (남은=%u)", unim->autofix_stale_bs);
            return TRUE; /* 취소된 교체의 삭제가 뒤늦게 일어나면 안 된다 */
        }
    }
    if (event->keyval == GDK_KEY_BackSpace && unim->autofix_bs_pending > 0) {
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

    /* 교체 체인 중 사용자 키는 보류한다(autofix_held_keys 주석). 단축키 조합은 순서가 문제 되지
     * 않으므로 그대로 둔다. 다만 Ctrl 을 떼기를 기다리는 되돌리기 중이면 Ctrl+Z 의 반복은 삼키고
     * (앱의 실행 취소가 돌면 지울 글이 달라진다), 다른 단축키가 오면 되돌리기를 포기한다. */
    if (unim->autofix_inject_id != 0 && unim->autofix_undo_preedit) {
        guint kv = event->keyval;
        guint cmd = event->state & (GDK_SHIFT_MASK | GDK_CONTROL_MASK | GDK_MOD1_MASK | GDK_SUPER_MASK);
        if (cmd == GDK_CONTROL_MASK && (kv == GDK_KEY_z || kv == GDK_KEY_Z))
            return TRUE;
        if ((cmd & ~GDK_SHIFT_MASK) && !(kv >= GDK_KEY_Shift_L && kv <= GDK_KEY_Hyper_R))
            autofix_abandon(unim);
    }
    if (unim_autofix_busy(unim)
        && !(event->state & (GDK_CONTROL_MASK | GDK_MOD1_MASK | GDK_SUPER_MASK))
        && (!unim->autofix_held_keys || unim->autofix_inject_id != 0
            || unim->autofix_held_keys->len < UNIM_AUTOFIX_HELD_MAX)) {
        unim_autofix_hold(unim, gdk_event_copy((GdkEvent *)event));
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

    /* 수정자 키만 눌린 경우 바이패스 (preedit에 영향 없이 앱으로 전달) */
    /* bare Alt_R 은 스킵하지 않는다 — 토글 여부는 데몬 toggle_keys 가 판정(§3.4). ISO_Level3_Shift(AltGr)는 유지. */
    if (event->keyval == GDK_KEY_Shift_L || event->keyval == GDK_KEY_Shift_R ||
        event->keyval == GDK_KEY_Control_L || event->keyval == GDK_KEY_Control_R ||
        event->keyval == GDK_KEY_Alt_L ||
        event->keyval == GDK_KEY_Super_L || event->keyval == GDK_KEY_Super_R ||
        event->keyval == GDK_KEY_Meta_L || event->keyval == GDK_KEY_Meta_R ||
        event->keyval == GDK_KEY_Hyper_L || event->keyval == GDK_KEY_Hyper_R ||
        event->keyval == GDK_KEY_Caps_Lock || event->keyval == GDK_KEY_Num_Lock ||
        event->keyval == GDK_KEY_Scroll_Lock ||
        event->keyval == GDK_KEY_ISO_Level3_Shift) {
        return FALSE;
    }

    /* 수정자 상태 변환 - DBus 호출용 비트필드.
     * ATF 핫키 판정에서도 쓰므로 한자/바이패스 분기보다 앞에서 계산한다. */
    guint mod_state = 0;
    if (event->state & GDK_SHIFT_MASK) mod_state |= (1 << 0);
    if (event->state & GDK_CONTROL_MASK) mod_state |= (1 << 2);
    if (event->state & GDK_MOD1_MASK) mod_state |= (1 << 3);  /* Alt */
    if (event->state & GDK_SUPER_MASK) mod_state |= (1 << 6);  /* Super = Mod4 — 엔진 from_x11_mask 비트 정렬 */
    if (event->state & GDK_LOCK_MASK) mod_state |= (1 << 1);  /* CapsLock */
    /* NumLock = Mod2 (키패드 자판) */
    if (gdk_keymap_get_num_lock_state(gdk_keymap_get_for_display(gdk_display_get_default()))) mod_state |= (1 << 4);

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
        unim_is_atf_hotkey(unim, event->keyval, mod_state & UNIM_HOTKEY_MOD_MASK);
    if (is_atf_hotkey) {
        UNIM_DEBUG("ATF 토글 핫키 일치 — 바이패스 없이 데몬 전달");
    }

    /* 한자 키 처리 (설정 기반) */
    gboolean is_hanja = FALSE;
    for (gsize i = 0; !is_atf_hotkey && i < unim->n_hanja_keysyms; i++) {
        if (event->keyval == unim->hanja_keysyms[i]) {
            is_hanja = TRUE;
            break;
        }
    }
    if (is_hanja) {
        gchar *target = NULL;
        UnimHanjaCandidate *candidates = NULL;
        gsize count = 0;

        /* 앱의 선택을 한자키보다 먼저 엔진에 반영(동기) — Wayland·X11 분기 모두 덮는다 */
        unim_push_selection_for_hanja(unim);

        /* Wayland: Hanja 키를 ProcessKeyEvent로 보내서 Push 시그널 발행
         * → GNOME extension이 팝업 처리 */
        gboolean is_wayland = FALSE;
#ifdef GDK_WINDOWING_WAYLAND
        GdkDisplay *display = gdk_display_get_default();
        if (GDK_IS_WAYLAND_DISPLAY(display)) {
            is_wayland = TRUE;
        }
#endif
        if (is_wayland) {
            UNIM_DEBUG("Wayland: Hanja 키 → ProcessKeyEvent (GNOME ext 팝업 위임)");
            UnimDbusKeyResult hanja_result;
            guint evdev = event->hardware_keycode - 8;
            if (unim_dbus_process_key(unim->dbus_ctx, event->keyval, evdev, event->state, &hanja_result)) {
                if (hanja_result.preedit) {
                    unim_emit_preedit(unim, hanja_result.preedit);
                }
                if (hanja_result.commit && strlen(hanja_result.commit) > 0) {
                    g_signal_emit_by_name(context, "commit", hanja_result.commit);
                } else if (hanja_result.consumed) {
                    /* 선택 변환(대상②)은 preedit 이 비어 is_composing 이 FALSE 다.
                     * 팝업(GNOME 확장)이 떠 있는 동안 Esc·방향키·Enter·Backspace 가
                     * 앱으로 새지 않게 idle 우회를 막는다. 해제는 HidePopup
                     * (on_hide_popup)·focus_out. 혹시 남아도 키가 데몬으로 갈 뿐이다. */
                    unim->popup_active = TRUE;
                }
                g_free(hanja_result.preedit);
                g_free(hanja_result.commit);
            }
            return TRUE;
        }

        /* X11: Standalone — unim-dbus RPC 호출 → unim-gui-gtk 가 팝업 전담 */
        if (unim_dbus_get_hanja_candidates(unim->dbus_ctx, &target, &candidates, &count)) {
            if (count > 0) {
                /* 후보 즉시 해제 (Standalone 모드: IM 모듈이 직접 표시 안 함) */
                unim_hanja_candidates_free(candidates, count);
                /* 팝업이 떠 있는 동안 Esc·방향키·Enter·Backspace 가 앱으로 새지 않게
                 * 한다(idle 우회 차단). 해제는 HidePopup 시그널(on_hide_popup). */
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

                gboolean sp_ok = unim_dbus_get_special_char_candidates(unim->dbus_ctx,
                        &sp_target, &sp_chars, &sp_count, &sp_top_row);
                UNIM_DEBUG("특수문자 조회 결과: ok=%d, target=%ld자, count=%zu",
                           sp_ok, sp_target ? (glong)g_utf8_strlen(sp_target, -1) : 0L, sp_count);
                if (sp_ok && sp_count > 0) {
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
                    guint evdev = event->hardware_keycode > 0
                                      ? event->hardware_keycode - 8
                                      : 0;
                    if (unim_dbus_process_key(unim->dbus_ctx,
                                              event->keyval,
                                              evdev,
                                              event->state,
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

    /* 조합 중이 아닌 경우, 특수키는 IM에서 처리하지 않고 앱으로 직접 전달 */
    /* (터미널에서 방향키, Backspace 등이 동작하도록 함)
     * 단 emoji popup 등 idle 트리거 popup 가시 중엔 우회 차단 — 그렇지 않으면
     * 화살표/Esc/Home/End/PgUp/PgDn 이 popup 으로 가지 않고 앱에 전달된다.
     * ATF 토글 핫키(Shift+F9 등)도 우회 대상에서 제외 — idle 에서 누르는 것이
     * 정상 사용이라 여기서 걸리면 데몬에 영영 도달하지 못한다. */
    if (!is_atf_hotkey && !unim_dbus_is_composing(unim->dbus_ctx) && !unim->popup_active) {
        /* 기능키 (F1~F12, 단 F9은 한자키로 위에서 처리됨) */
        if (event->keyval >= GDK_KEY_F1 && event->keyval <= GDK_KEY_F12) {
            return FALSE;
        }
        /* 방향키 */
        if (event->keyval >= GDK_KEY_Left && event->keyval <= GDK_KEY_Down) {
            unim_dbus_bypass_key_hint(unim->dbus_ctx, event->keyval, mod_state);
            return FALSE;
        }
        /* 네비게이션 키 */
        if (event->keyval == GDK_KEY_Home || event->keyval == GDK_KEY_End ||
            event->keyval == GDK_KEY_Page_Up || event->keyval == GDK_KEY_Page_Down ||
            event->keyval == GDK_KEY_Insert || event->keyval == GDK_KEY_Delete) {
            if (event->keyval != GDK_KEY_Insert) {
                unim_dbus_bypass_key_hint(unim->dbus_ctx, event->keyval, mod_state);
            }
            return FALSE;
        }
        /* Escape (조합 중이 아니면 앱으로) — 단, 음성 입력이 듣는 중이면 데몬에 보낸다:
         * 맨 Esc 는 음성 중지 키라 엔진이 소비한다(조합·팝업 없을 때만; 아니면 미소비로 돌아와
         * 종전대로 앱에 간다). 듣는 중이 아니면 종전과 똑같이 바이패스한다. */
        if (event->keyval == GDK_KEY_Escape && !unim_dbus_voice_active(unim->dbus_ctx)) {
            return FALSE;
        }
    }

    /* mod_state 는 ATF 핫키 판정 때문에 위(한자 분기 앞)에서 이미 계산했다 */

    /* GDK hardware_keycode = X11 keycode = evdev + 8 */
    guint evdev_code = (event->hardware_keycode > 8) ? (event->hardware_keycode - 8) : 0;
    
    /* 민감 필드에선 keyval(해석된 키심) 마스킹으로 평문 잔류 방지. */
    {
        char kb[16], eb[16];
        UNIM_DEBUG("키 입력: keyval=%s, evdev=%s, state=0x%x",
                   unim_is_sensitive(unim) ? "***" : unim_key_for_log(event->keyval, kb),
                   unim_evdev_for_log(evdev_code, eb), mod_state);
    }

    g_clear_pointer(&unim->autofix_undo_preedit, g_free);
    if (!unim_is_sensitive(unim) && (mod_state & (1 << 2)) && (event->keyval == GDK_KEY_z || event->keyval == GDK_KEY_Z)) {
        unim->autofix_undo_preedit = unim_dbus_get_preedit(unim->dbus_ctx);
        if (!unim->autofix_undo_preedit)
            unim->autofix_undo_preedit = g_strdup("");
    }

    /* DBus를 통해 키 처리 */
    UnimDbusKeyResult result;
    if (!unim_dbus_process_key(unim->dbus_ctx, event->keyval, evdev_code, mod_state, &result)) {
        UNIM_DEBUG("DBus 키 처리 실패");
        return FALSE;
    }

    UNIM_DEBUG("엔진 결과: consumed=%d, preedit=%s, commit=%s",
               result.consumed,
               unim_mask(unim, result.preedit),
               unim_mask(unim, result.commit));

    /* 선택 영역 삭제 처리 */
    /* commit 도 preedit 도 없는 "빈 소비 키"는 아무것도 넣지 않으므로 선택을 지우지 않는다(GTK4 와 같다). */
    if (result.consumed &&
        ((result.commit && result.commit[0]) || (result.preedit && result.preedit[0]))) {
        /* 최신 주변 텍스트 획득 요청 */
        gboolean handled = FALSE;
        g_signal_emit_by_name(context, "retrieve-surrounding", &handled);

        if (handled && unim->surrounding_text && unim->cursor_index != unim->selection_index) {
            gint start_index = MIN(unim->cursor_index, unim->selection_index);
            gint end_index = MAX(unim->cursor_index, unim->selection_index);
            
            /* 바이트 오프셋을 문자 오프셋으로 변환 */
            gint start_char = g_utf8_pointer_to_offset(unim->surrounding_text, 
                                                       unim->surrounding_text + start_index);
            gint end_char = g_utf8_pointer_to_offset(unim->surrounding_text, 
                                                     unim->surrounding_text + end_index);
            
            gint offset = start_char - g_utf8_pointer_to_offset(unim->surrounding_text, 
                                                              unim->surrounding_text + unim->cursor_index);
            gint len = end_char - start_char;

            UNIM_DEBUG("선택 영역 삭제: offset=%d, len=%d", offset, len);
            g_signal_emit_by_name(context, "delete-surrounding", offset, len);
            
            /* 삭제 후 캐시 무효화 */
            unim->cursor_index = unim->selection_index = start_index;
        }
    }

    /* 커밋 처리 */
    if (result.commit && strlen(result.commit) > 0) {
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
    if (!result.consumed && unim_keypad_char(event->keyval, mod_state, keypad_char)) {
        g_signal_emit_by_name(context, "commit", keypad_char);
        return TRUE;
    }

    return result.consumed;
}

/* GtkInputPurpose → UNIM ContentPurpose 변환 */
static guint
gtk3_input_purpose_to_unim(GtkInputPurpose purpose)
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

/* 현재 input-purpose 판정 — 1차: GtkIMContext(context 자신)의 "input-purpose"
 * 프로퍼티(업스트림 im-ibus.so 와 동일 소스, strings 로 문자열 확인됨). GtkEntry/
 * GtkTextView 는 gtk_im_context_set_client_window 전후로 g_object_set 을 통해 이
 * 프로퍼티를 컨텍스트에 전파하는 것이 GTK3 의 정석 경로다(Gtk-3.0.gir InputPurpose,
 * writable=1, 기본값 FREE_FORM).
 * 2차(보조, 1차가 FREE_FORM 일 때만 강등 적용): client_window → 위젯 역추적으로 얻은
 * input-purpose. 컨텍스트 프로퍼티를 채우지 않는 비표준/구형 위젯을 위한 폴백이며,
 * 이 폴백마저 실패하면(이중 관문 실패) 조용히 드랍하지 않고 경고 로그만 남긴 채
 * FREE_FORM(Normal) 을 반환한다 — 이후 unim_update_content_purpose 가 그 값을 그대로
 * 전송하므로 "무송신" 케이스가 사라진다(감사 결함3 재현 경로 차단). */
static GtkInputPurpose
unim_resolve_input_purpose(UnimIMContext *unim)
{
    GtkInputPurpose purpose = GTK_INPUT_PURPOSE_FREE_FORM;
    g_object_get(unim, "input-purpose", &purpose, NULL);

    if (purpose == GTK_INPUT_PURPOSE_FREE_FORM && unim->client_window) {
        GtkWidget *widget = NULL;
        gdk_window_get_user_data(unim->client_window, (gpointer*)&widget);
        if (widget && GTK_IS_WIDGET(widget)) {
            GParamSpec *pspec = g_object_class_find_property(
                G_OBJECT_GET_CLASS(widget), "input-purpose");
            if (pspec) {
                g_object_get(widget, "input-purpose", &purpose, NULL);
            }
        } else {
            UNIM_DEBUG("input-purpose 위젯 역추적 실패 (client_window 위젯 없음) "
                       "— Normal 로 판정하여 계속 진행");
        }
    }

    return purpose;
}

/* purpose 를 UNIM 값으로 변환해 캐시 비교 후(dedupe) 변경 시에만 데몬에 전송.
 * unim->content_purpose(로그 마스킹 판정용 캐시)는 무변화 시에도 최신값을 이미
 * 담고 있으므로 별도 갱신이 필요 없다 — 여기서만 갱신하는 단일 소스.
 * force: focus_in 전용(GTK4 와 동일 규약) — 캐시는 로컬 상태일 뿐 데몬 도달을
 * 보장하지 않으므로(dbus_ctx 부재 구간 등) 포커스 진입 시엔 dedupe 를 건너뛰고
 * 반드시 재전송해 데몬 상태를 재동기화한다. */
static void
unim_update_content_purpose(UnimIMContext *unim, GtkInputPurpose gtk_purpose,
                            gboolean force)
{
    guint unim_purpose = gtk3_input_purpose_to_unim(gtk_purpose);

    if (!force && unim->content_purpose == unim_purpose) {
        return; /* 무변화 — SetContentType 호출 폭주 억제 */
    }
    unim->content_purpose = unim_purpose;

    if (unim->dbus_ctx) {
        unim_dbus_set_content_type(unim->dbus_ctx, unim_purpose);
        UNIM_DEBUG("content_type 전송: gtk_purpose=%d, unim_purpose=%u",
                   (int)gtk_purpose, unim_purpose);
    }
}

/* GtkIMContext 자신의 input-purpose/input-hints 프로퍼티 변경 알림 (mid-focus 갱신,
 * 감사 결함3). 힌트 값 자체는 판정에 쓰지 않는다 — GTK3 GtkInputPurpose 는 Clutter 와
 * 달리 PASSWORD/PIN 을 이미 별도 enum 값으로 직접 제공하므로 hidden-text 류 힌트
 * 보조판정이 필요 없다(T1 GNOME 확장의 Clutter 폴백과 다른 지점). 두 시그널 모두
 * 동일하게 "재판정"만 트리거하고 실제 전송 여부는 unim_update_content_purpose 의
 * dedupe 가 결정한다. */
static void
on_notify_input_purpose(GObject *object, GParamSpec *pspec, gpointer user_data)
{
    (void)object;
    (void)pspec;
    UnimIMContext *unim = UNIM_IM_CONTEXT(user_data);

    GtkInputPurpose purpose = unim_resolve_input_purpose(unim);
    unim_update_content_purpose(unim, purpose, FALSE);
}

static void
unim_im_context_focus_in(GtkIMContext *context)
{
    UnimIMContext *unim = UNIM_IM_CONTEXT(context);

    UNIM_DEBUG("focus_in 호출 (window_id: %s)", unim->window_id);

    if (unim->dbus_ctx) {
        unim_dbus_focus_in(unim->dbus_ctx, unim->window_id);
        /* 대상③ 능력 선언 — 교체 가능 + 선택 신뢰(위젯 직접 조회·SELECTION_UNKNOWN 힌트).
         * FocusIn 마다 보낸다(멱등). */
        unim_dbus_set_client_capabilities(unim->dbus_ctx,
            UNIM_CAP_REPLACE_SURROUNDING | UNIM_CAP_SELECTION_RELIABLE);

        /* client_window/위젯 유무와 무관하게 항상 판정하고, force=TRUE 로 dedupe 를
         * 건너뛰어 항상 전송한다(감사 결함3 — 이전에는 client_window 관문 안에서만
         * 전송해 위젯 역추적 실패 시 stale purpose 가 잔존했다). */
        GtkInputPurpose purpose = unim_resolve_input_purpose(unim);
        unim_update_content_purpose(unim, purpose, TRUE);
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

    /* 1. 조합 중인 글자를 커밋 */
    if (unim->dbus_ctx) {
        unim_dbus_focus_out(unim->dbus_ctx, &commit);
        
        /* 조합 중이던 문자 커밋 */
        if (commit && strlen(commit) > 0) {
            UNIM_DEBUG("focus_out 커밋: %s", unim_mask(unim, commit));
            g_signal_emit_by_name(context, "commit", commit);
        }
        g_free(commit);

        /* preedit 클리어 (preedit-end까지 발사) */
        unim_emit_preedit(unim, "");

        /* 이탈 시 Normal 복귀(감사 결함3) — 다음에 포커스를 받는 다른 필드/앱에
         * Password/Pin 등이 잔존해 한글 입력이 계속 차단되는 크로스 필드 누출을
         * 막는다. T1 GNOME 확장과 동일 규약: 리셋 지점은 reset 이 아니라 focus_out
         * (reset 은 필드 내부 조합 취소일 뿐이라 그 안에서 풀리면 안 됨 — 아래 참조).
         * 이미 Normal 이면 unim_update_content_purpose 의 dedupe 로 재전송 생략. */
        unim_update_content_purpose(unim, GTK_INPUT_PURPOSE_FREE_FORM, FALSE);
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

    /* 진행 중인 XTest 교체 체인과 보류 키는 건드리지 않는다. 포커스는 그대로이고 이미 나간
     * 주입 BS 가 돌아오므로 체인을 끝까지 가게 둔다(버리면 새 커서 자리 글자를 지운다). */

    /* content_purpose 는 여기서 건드리지 않는다 — reset 은 필드 "내부" 조합 취소
     * 이벤트(예: 비밀번호 필드 안에서 Escape 한 번)라, 여기서 Normal 로 되돌리면
     * 그 즉시 같은 필드 안에서 차단이 풀리는 회귀가 된다. 위 focus_out 이 유일한
     * 리셋 지점이다. */

    /* 1. 조합 중인 글자를 먼저 커밋 */
    if (unim->dbus_ctx) {
        unim_dbus_reset(unim->dbus_ctx, &commit);
        
        if (commit && strlen(commit) > 0) {
            UNIM_DEBUG("reset 커밋: %s", unim_mask(unim, commit));
            g_signal_emit_by_name(context, "commit", commit);
        }
        g_free(commit);

        /* preedit 클리어 (preedit-end까지 발사) */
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
unim_im_context_set_client_window(GtkIMContext *context, GdkWindow *window)
{
    UnimIMContext *unim = UNIM_IM_CONTEXT(context);
    unim->client_window = window;
}

static void
unim_im_context_get_preedit_string(GtkIMContext *context, gchar **str,
                                    PangoAttrList **attrs, gint *cursor_pos)
{
    UnimIMContext *unim = UNIM_IM_CONTEXT(context);

    /* 위젯에 마지막으로 알린 preedit(last_preedit)을 돌려준다 — DBus 캐시가 아니다.
     * 캐시는 ProcessKeyEvent 응답 직후(commit 발사 전)에 이미 새 값으로 바뀐다.
     * GtkEntry 는 commit 처리 중에 레이아웃을 다시 만들며 이 함수를 부르는데, 그때
     * 새 캐시를 주면 위젯이 preedit-changed 로 받아 둔 옛 preedit 길이·커서와 어긋나
     * pango_layout_get_cursor_pos 범위 초과(Pango-CRITICAL)가 난다. preedit-changed
     * 를 쏘는 unim_emit_preedit 만 last_preedit 을 바꾸므로 둘은 항상 일치한다
     * (GTK4 immodule.c 와 같은 수정). */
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

        /* 커서 위치를 데몬에 보고 (팝업 포지셔닝용)
         *
         * GTK3 좌표 단위 (GTK4 immodule.c calculate_popup_position 와 동일 패턴):
         *   area->x, area->y           → 논리 픽셀 (window-local, scale_factor 미반영)
         *   gdk_window_get_origin 결과 → X11 framebuffer 물리 픽셀 (root coords, device px)
         *   unim_dbus_report_cursor_rect → 물리 픽셀 기대 (popup_positioning.rs)
         *
         * gdk_window_get_root_coords 는 일부 fractional scaling 환경에서 입력 단위 처리가
         * 모호 → gdk_window_get_origin + 명시적 scale 곱하기로 일관성 보장.
         * GDK_SCALE=1 (일반 환경) 에서는 scale=1 이라 곱해도 결과 동일.
         */
        if (unim->dbus_ctx && unim->client_window) {
            gint scale = gdk_window_get_scale_factor(unim->client_window);
            if (scale < 1) scale = 1;

            gint origin_x = 0, origin_y = 0;
            gdk_window_get_origin(unim->client_window, &origin_x, &origin_y);

            /* 논리 좌표를 물리 픽셀로 변환한 뒤 window root offset 더하기 */
            gint abs_x = (area->x * scale) + origin_x;
            gint abs_y = (area->y * scale) + origin_y;
            gint abs_w = area->width * scale;
            gint abs_h = area->height * scale;

            unim_dbus_report_cursor_rect(unim->dbus_ctx,
                                          abs_x, abs_y,
                                          abs_w, abs_h);
        }
    }
}

static void
unim_im_context_set_surrounding(GtkIMContext *context, const gchar *text,
                                 gint len, gint cursor_index)
{
    UnimIMContext *unim = UNIM_IM_CONTEXT(context);

    /* 비밀번호·PIN 칸의 주변 글은 평문이다 — 캐시하지도 세션 버스로 보내지도 않는다.
     * 빈 보고만 보내 데몬의 보고 수신 상태는 유지한다. */
    if (unim_is_sensitive(unim)) {
        text = "";
        len = 0;
        cursor_index = 0;
    }

    g_free(unim->surrounding_text);
    if (len < 0) {
        unim->surrounding_text = g_strdup(text);
    } else {
        unim->surrounding_text = g_strndup(text, len);
    }
    unim->cursor_index = cursor_index;
    
    /* GTK3 set_surrounding 에는 anchor 가 없으므로 cursor_index 와 동일하게 설정한다.
     * 앱의 선택(anchor)은 한자키 직전 unim_push_selection_for_hanja 가 복원한다. */
    unim->selection_index = cursor_index;

    UNIM_DEBUG("surrounding 업데이트: cursor=%d, len=%s",
               cursor_index, unim_mask(unim, unim->surrounding_text));

    /* Surrounding text를 DBus로 전달 (ReplaceSurroundingText 검증 조회 중에는 생략) */
    if (unim->dbus_ctx && unim->surrounding_text && !unim->suppress_surrounding_send) {
        /* 바이트 오프셋 → 문자 오프셋 변환 */
        guint cursor_char = (guint)g_utf8_pointer_to_offset(
            unim->surrounding_text, unim->surrounding_text + cursor_index);
        unim_dbus_set_surrounding_text(unim->dbus_ctx,
                                        unim->surrounding_text,
                                        cursor_char, cursor_char);
    }
}

/* 모듈 정보 */
static const GtkIMContextInfo unim_info = {
    .context_id = UNIM_IM_CONTEXT_ID,
    .context_name = UNIM_IM_CONTEXT_NAME,
    .domain = "unim",
    .domain_dirname = "",
    .default_locales = "ko:*"
};

static const GtkIMContextInfo *info_list[] = {
    &unim_info
};

/* GTK3 IM 모듈 엔트리 포인트 */
G_MODULE_EXPORT void
im_module_init(GTypeModule *module)
{
    unim_im_context_register_type(module);
}

G_MODULE_EXPORT void
im_module_exit(void)
{
    /* 정리 작업 */
}

G_MODULE_EXPORT void
im_module_list(const GtkIMContextInfo ***contexts, int *n_contexts)
{
    *contexts = info_list;
    *n_contexts = G_N_ELEMENTS(info_list);
}

G_MODULE_EXPORT GtkIMContext *
im_module_create(const gchar *context_id)
{
    if (g_strcmp0(context_id, UNIM_IM_CONTEXT_ID) == 0) {
        return g_object_new(UNIM_TYPE_IM_CONTEXT, NULL);
    }
    return NULL;
}
