/* Fixture: unchecked mallocs, which `malloc($SIZE)` matches. */

#include <stdlib.h>
#include <string.h>

struct buffer {
    char *data;
    size_t len;
};

struct buffer *buffer_new(size_t len)
{
    struct buffer *buf = malloc(sizeof(struct buffer));
    buf->data = malloc(len);
    buf->len = len;
    return buf;
}

void buffer_free(struct buffer *buf)
{
    if (buf == NULL) {
        return;
    }
    free(buf->data);
    free(buf);
}

size_t buffer_len(const struct buffer *buf)
{
    return buf->len;
}
