/* tizenforge declares these functions of libavcodec_common.so.55, a private FFmpeg 2.2 build of the TV with later
 * additions. The devel packages do not have its headers. */

#include <stdint.h>
#include "avutil_common.h"

typedef struct AVCodec AVCodec;
typedef struct AVCodecContext AVCodecContext;

/* Only the first fields. av_packet_alloc makes the structure. */
typedef struct AVPacket {
    void *buf;
    int64_t pts;
    int64_t dts;
    uint8_t *data;
    int size;
} AVPacket;

/* Only the first fields. avcodec_parameters_alloc makes the structure. */
typedef struct AVCodecParameters {
    int codec_type;
    int codec_id;
    uint32_t codec_tag;
    uint8_t *extradata;
    int extradata_size;
} AVCodecParameters;

void avcodec_register_all(void);
AVCodec *avcodec_find_decoder_by_name(const char *name);
AVCodecContext *avcodec_alloc_context3(const AVCodec *codec);
int avcodec_open2(AVCodecContext *context, const AVCodec *codec, AVDictionary **options);
AVCodecParameters *avcodec_parameters_alloc(void);
void avcodec_parameters_free(AVCodecParameters **parameters);
int avcodec_parameters_from_context(AVCodecParameters *parameters, const AVCodecContext *context);
int avcodec_parameters_to_context(AVCodecContext *context, const AVCodecParameters *parameters);
void avcodec_free_context(AVCodecContext **context);
int avcodec_decode_audio4(AVCodecContext *context, AVFrame *frame, int *got_frame, const AVPacket *packet);
void avcodec_flush_buffers(AVCodecContext *context);
AVPacket *av_packet_alloc(void);
void av_packet_free(AVPacket **packet);
