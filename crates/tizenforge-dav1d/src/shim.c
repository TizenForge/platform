// The shim keeps the struct layouts of dav1d out of the Rust code.
#include <errno.h>
#include <limits.h>
#include <stdlib.h>
#include <string.h>

#include "dav1d/dav1d.h"

struct tizenforge_dav1d_picture {
    const void *data[3];
    ptrdiff_t stride[2];
    int width, height, layout, bit_depth;
    int primaries, transfer, matrix, full_range;
    Dav1dPicture *picture;
};

static void keep(const uint8_t *data, void *cookie) {
    (void)data;
    (void)cookie;
}

void tizenforge_dav1d_free(Dav1dPicture *picture) {
    dav1d_picture_unref(picture);
    free(picture);
}

// Decodes the first picture. The data must live until the function returns.
int tizenforge_dav1d_decode(const uint8_t *data, size_t size, int threads, unsigned max_pixels,
                            struct tizenforge_dav1d_picture *out) {
    Dav1dSettings settings;
    Dav1dContext *context = NULL;
    Dav1dData input = {0};
    Dav1dPicture *picture = calloc(1, sizeof(*picture));
    if (!picture) return -ENOMEM;

    dav1d_default_settings(&settings);
    settings.n_threads = threads;
    settings.max_frame_delay = 1;
    settings.frame_size_limit = max_pixels;
    // A layered image gives its highest layer only.
    settings.all_layers = 0;
    int r = dav1d_open(&context, &settings);
    if (r) goto out;
    r = dav1d_data_wrap(&input, data, size, keep, NULL);
    if (r) goto out;
    do {
        if (input.sz) {
            r = dav1d_send_data(context, &input);
            if (r && r != DAV1D_ERR(EAGAIN)) break;
        }
        r = dav1d_get_picture(context, picture);
    } while (r == DAV1D_ERR(EAGAIN) && input.sz);
    // With threads, a picture can need a second call after all data is in.
    if (r == DAV1D_ERR(EAGAIN)) r = dav1d_get_picture(context, picture);
out:
    if (input.sz) dav1d_data_unref(&input);
    // The picture holds its own reference to the memory, so it lives longer than the decoder.
    if (context) dav1d_close(&context);
    if (r) {
        free(picture);
        return r;
    }
    memcpy(out->data, picture->data, sizeof(out->data));
    memcpy(out->stride, picture->stride, sizeof(out->stride));
    out->width = picture->p.w;
    out->height = picture->p.h;
    out->layout = picture->p.layout;
    out->bit_depth = picture->p.bpc;
    out->primaries = picture->seq_hdr->pri;
    out->transfer = picture->seq_hdr->trc;
    out->matrix = picture->seq_hdr->mtrx;
    out->full_range = picture->seq_hdr->color_range;
    out->picture = picture;
    return 0;
}
