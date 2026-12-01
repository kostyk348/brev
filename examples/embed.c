/* embed.c — проверка, что BREV действительно встраивается в чужую программу.
 *
 * Сборка и запуск:
 *   cc -O2 -o /tmp/embed embed.c -L../target/release -lbrev
 *   LD_LIBRARY_PATH=../target/release /tmp/embed
 */
#include <stdio.h>
#include <string.h>

extern const char *brev_version(void);
extern char *brev_eval(const char *source);
extern void brev_free(char *text);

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
    return 0;
}
