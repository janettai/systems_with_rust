// A tiny C library for chapter 10.
#include <stddef.h>

// Mean of n doubles. Returns 0.0 when n == 0.
double stats_mean(const double *xs, size_t n);

// Calls `visit(ctx, key, value)` for each entry of a built-in table,
// stopping early if `visit` returns non-zero. Returns the number visited.
typedef int (*visit_fn)(void *ctx, const char *key, int value);
int table_for_each(visit_fn visit, void *ctx);

// Returns a newly malloc'd greeting. The caller must release it with greet_free.
char *greet(const char *name);
void greet_free(char *s);
