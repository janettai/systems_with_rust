#include "stats.h"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

double stats_mean(const double *xs, size_t n) {
    if (n == 0) return 0.0;
    double sum = 0.0;
    for (size_t i = 0; i < n; i++) sum += xs[i];
    return sum / (double)n;
}

static const struct { const char *key; int value; } TABLE[] = {
    {"apple", 3}, {"banana", 7}, {"cherry", 1}, {"durian", 9},
};

int table_for_each(visit_fn visit, void *ctx) {
    int n = 0;
    for (size_t i = 0; i < sizeof TABLE / sizeof TABLE[0]; i++) {
        n++;
        if (visit(ctx, TABLE[i].key, TABLE[i].value) != 0) break;
    }
    return n;
}

char *greet(const char *name) {
    size_t len = strlen("hello, ") + strlen(name) + 2;
    char *out = malloc(len);
    if (out) snprintf(out, len, "hello, %s!", name);
    return out;
}

void greet_free(char *s) { free(s); }
