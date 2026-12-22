/* tizenforge declares these functions of libavutil_common.so.52, the library of avcodec_common.h. */

#include <stddef.h>
#include <stdint.h>

typedef struct AVDictionary AVDictionary;

/* Only the first fields. av_frame_alloc makes the structure. */
typedef struct AVFrame {
    uint8_t *data[8];
    int linesize[8];
    uint8_t **extended_data;
    int width;
    int height;
    int nb_samples;
    int format;
} AVFrame;

void *av_memdup(const void *data, size_t size);
AVFrame *av_frame_alloc(void);
void av_frame_free(AVFrame **frame);
int av_frame_get_channels(const AVFrame *frame);
int64_t av_frame_get_channel_layout(const AVFrame *frame);
int av_frame_get_sample_rate(const AVFrame *frame);
int av_dict_set(AVDictionary **dictionary, const char *key, const char *value, int flags);
void av_dict_free(AVDictionary **dictionary);
