cmake_minimum_required(VERSION 3.16)
project(unim-test-xim C)

set(CMAKE_C_STANDARD 11)
set(CMAKE_C_STANDARD_REQUIRED ON)

# ─── Dependencies ────────────────────────────────────────────────────────
find_package(X11 REQUIRED)
find_package(PkgConfig REQUIRED)

pkg_check_modules(XFT REQUIRED xft)
pkg_check_modules(FONTCONFIG REQUIRED fontconfig)
pkg_check_modules(GIO REQUIRED gio-2.0)

# ─── 공통 테스트 라이브러리 ───────────────────────────────────────────────
add_subdirectory(${CMAKE_CURRENT_SOURCE_DIR}/../common ${CMAKE_CURRENT_BINARY_DIR}/common)

# ─── Sources ─────────────────────────────────────────────────────────────
# 화면·필드·로그·DBus 는 전부 tools/tests/common 이 담당한다.
# 이 앱이 직접 가진 것은 Xlib 창 · XIM 결합 · Xft 렌더뿐이다.
set(SOURCES
    src/main.c
)

# ─── Executable ──────────────────────────────────────────────────────────
add_executable(unim-test-xim ${SOURCES})

target_include_directories(unim-test-xim PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}/src
    ${CMAKE_CURRENT_SOURCE_DIR}/../common
    ${X11_INCLUDE_DIR}
    ${XFT_INCLUDE_DIRS}
    ${FONTCONFIG_INCLUDE_DIRS}
    ${GIO_INCLUDE_DIRS}
)

target_link_libraries(unim-test-xim
    ${X11_LIBRARIES}
    ${XFT_LIBRARIES}
    ${FONTCONFIG_LIBRARIES}
    ${GIO_LIBRARIES}
    unim-test-common
)

# ─── Install ─────────────────────────────────────────────────────────────
install(TARGETS unim-test-xim DESTINATION bin)
