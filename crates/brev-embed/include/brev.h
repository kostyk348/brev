/* brev.h — C ABI для встраивания BREV (W5: эффекты через vtable).
 *
 * Обычная сборка:
 *   cc -O2 -o embed example.c -L../target/release -lbrev
 *   LD_LIBRARY_PATH=../target/release ./embed
 *
 * Два способа исполнения:
 *   brev_eval(src)           — старый путь: :fs/:proc/:time/:rand/:env бьют
 *                              по ОС хоста, :net недоступен;
 *   brev_eval_ctx(ctx, ...)  — все эффекты идут через хуки BrevVtable; NULL
 *                              хук = E-CAP (не ловится attempt), маска ctx->caps
 *                              дополнительно ограничивает caps(:x) программы.
 *
 * Контракт хука: возврат 0 = успех, ненулевое = ошибка (msg в *err,
 * NUL-терминированная строка, освобождается release(user, err, 0)).
 * Данные возвращаются как (ptr, len) и освобождаются
 * release(user, ptr, len); ptr == NULL при len == 0 — пустой буфер.
 * Списки (fs_ls) — NUL-разделённые имена в одном буфере.
 * release обязателен, если хоть один хук выделяет память.
 */
#ifndef BREV_H
#define BREV_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define BREV_CAP_FS    (1u << 0)
#define BREV_CAP_TIME  (1u << 1)
#define BREV_CAP_RAND  (1u << 2)
#define BREV_CAP_ENV   (1u << 3)
#define BREV_CAP_PROC  (1u << 4)
#define BREV_CAP_NET   (1u << 5)
#define BREV_CAP_ALL   0x3fu

typedef void (*brev_release_fn)(void *user, void *ptr, size_t len);

typedef struct BrevVtable {
    brev_release_fn release;

    int (*fs_read)(void *user, const char *path,
                   char **out, size_t *out_len, char **err);
    int (*fs_write)(void *user, const char *path,
                    const char *data, size_t data_len,
                    int64_t *written, char **err);
    int (*fs_ls)(void *user, const char *dir,
                 char **out, size_t *out_len, char **err);
    int (*fs_stat)(void *user, const char *path,
                   int *exists, int *is_dir, int *is_file,
                   int64_t *size, char **err);
    int (*fs_mkdir)(void *user, const char *path, char **err);
    int (*fs_canonicalize)(void *user, const char *path,
                           char **out, size_t *out_len, char **err);

    int (*proc_exec)(void *user, const char *prog,
                     const char *const *argv, size_t argc,
                     int64_t *code,
                     char **out, size_t *out_len,
                     char **err_out, size_t *err_len,
                     char **err);

    int (*time_now)(void *user, int64_t *secs);
    int (*rand_next)(void *user, uint64_t *state, double *value);
    int (*env_get)(void *user, const char *key,
                   char **out, size_t *out_len, int *found, char **err);

    int (*net_connect)(void *user, const char *host, int32_t port,
                       int32_t timeout_ms, int64_t *fd, char **err);
    int (*net_send)(void *user, int64_t fd, const char *data, size_t len,
                    int64_t *sent, char **err);
    int (*net_recv)(void *user, int64_t fd, size_t max, int *closed,
                    char **out, size_t *out_len, char **err);
    int (*net_close)(void *user, int64_t fd, char **err);
} BrevVtable;

typedef struct BrevCtx {
    const BrevVtable *vtable; /* NULL: ни один эффект не предоставлен */
    void *user;               /* возвращается первым аргументом хука */
    uint32_t caps;            /* маска BREV_CAP_*; 0 = никаких */
    int64_t fuel;             /* 0 = по умолчанию (10 000 000) */
    int32_t max_depth;        /* 0 = по умолчанию (512) */
    int64_t max_alloc;        /* W7: бюджет аллокаций в байтах; 0 = 64 МиБ */
} BrevCtx;

const char *brev_version(void);
char *brev_eval(const char *source);
char *brev_eval_ctx(const BrevCtx *ctx, const char *source,
                    const char *const *argv, int argc);
void brev_free(char *text);

#ifdef __cplusplus
}
#endif

#endif /* BREV_H */
