/* embed.c — проверка, что BREV действительно встраивается в чужую программу.
 *
 * Сборка и запуск:
 *   cc -O2 -o /tmp/embed embed.c -L../target/release -lbrev
 *   LD_LIBRARY_PATH=../target/release /tmp/embed
 */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "../crates/brev-embed/include/brev.h"

/* --- виртуальная ФС: свой vtable, никакой хост-ФС --- */
static char *dup_str(const char *text) {
    size_t n = strlen(text) + 1;
    char *copy = (char *)malloc(n);
    if (copy != NULL) {
        memcpy(copy, text, n);
    }
    return copy;
}

static void virt_release(void *user, void *ptr, size_t len) {
    (void)user;
    (void)len;
    free(ptr);
}

static int virt_read(void *user, const char *path,
                     char **out, size_t *out_len, char **err) {
    int *calls = (int *)user;
    (*calls)++;
    if (strcmp(path, "/virtual") == 0) {
        const char *data = "virtual hello";
        size_t n = strlen(data);
        char *buf = (char *)malloc(n ? n : 1);
        if (buf == NULL) {
            *err = dup_str("out of memory");
            return 1;
        }
        memcpy(buf, data, n);
        *out = buf;
        *out_len = n;
        return 0;
    }
    *err = dup_str("no such virtual file");
    return 1;
}

static BrevVtable virt_vtable = {
    .release = virt_release,
    .fs_read = virt_read,
};

static char *run_ctx(const BrevCtx *ctx, const char *source) {
    return brev_eval_ctx(ctx, source, NULL, 0);
}

int main(void) {
    printf("brev version: %s\n", brev_version());

    const char *programs[] = {
        "sum_to(n) = 0 when n = 0. sum_to(n) = n + sum_to(n - 1). sum_to(100).",
        "record Point(x y). p = Point(3 4). p:x + p:y.",
        "f(x) = x + 1",                     /* ошибка разбора — значением */
        "spin(n) = spin(n + 1). spin(0).",  /* ошибка исполнения — значением */
    };
    for (int i = 0; i < 4; i++) {
        char *answer = brev_eval(programs[i]);
        if (answer == NULL) {
            printf("program %d: NULL\n", i);
            return 1;
        }
        printf("program %d: %s\n", i, answer);
        brev_free(answer);
    }

    /* NULL-источник не должен ронять хост */
    char *empty = brev_eval(NULL);
    printf("null source: %s\n", empty);
    brev_free(empty);
    brev_free(NULL);

    /* W5: vtable-хуки. 1) свой vtable отдаёт виртуальный read */
    int calls = 0;
    BrevCtx ctx = { .vtable = &virt_vtable, .user = &calls, .caps = BREV_CAP_ALL };
    char *answer = run_ctx(&ctx, "caps(:fs). read(\"/virtual\").");
    printf("virtual read: %s (hook calls=%d)\n", answer, calls);
    brev_free(answer);

    /* 2) программа без caps(:fs) — E-CAP ДО вызова хука */
    int before = calls;
    answer = run_ctx(&ctx, "read(\"/virtual\").");
    printf("without caps: %s (hook calls delta=%d)\n", answer, calls - before);
    brev_free(answer);

    /* 3) :fs без хука (vtable без fs_read) — отказ E-CAP, attempt не ловит */
    BrevVtable no_fs = { .release = virt_release };
    BrevCtx bare = { .vtable = &no_fs, .user = NULL, .caps = BREV_CAP_ALL };
    answer = run_ctx(&bare, "caps(:fs). r = attempt(\\() read(\"/virtual\")). r.");
    printf("no fs hook: %s\n", answer);
    brev_free(answer);

    /* 4) маска caps хоста сильнее объявления программы */
    BrevCtx no_caps = { .vtable = &virt_vtable, .user = &calls, .caps = 0 };
    answer = run_ctx(&no_caps, "caps(:fs). read(\"/virtual\").");
    printf("host mask denies: %s\n", answer);
    brev_free(answer);

    /* 5) argv передаётся в язык как args() */
    const char *argv[] = { "alpha", "beta" };
    BrevCtx with_args = { .vtable = &virt_vtable, .user = &calls, .caps = BREV_CAP_ALL };
    answer = brev_eval_ctx(&with_args, "caps(:env). args().", argv, 2);
    printf("argv: %s\n", answer);
    brev_free(answer);

    /* 6) W7: бюджет аллокаций в контексте хоста — E-LIMIT вместо роста RAM */
    BrevCtx tight = { .vtable = &virt_vtable, .user = &calls, .caps = BREV_CAP_ALL,
                      .fuel = 0, .max_depth = 0, .max_alloc = 4096 };
    answer = run_ctx(&tight, "grow(s) = grow(s + s). grow(\"x\").");
    printf("max_alloc: %s\n", answer);
    brev_free(answer);

    return 0;
}
