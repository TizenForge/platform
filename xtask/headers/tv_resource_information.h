/* tizenforge declares these functions of libtv-resource-information.so.1, a private library of the TV without a
 * header. The signatures come from the library of the S90C (tv-resource-information 1.24). */

/* A list of the video decoders of the TV. The list and each decoder keep a cursor, so one thread walks them at a time. */
typedef struct ri_resource_list ri_resource_list;
typedef struct ri_video_decoder ri_video_decoder;
typedef struct ri_video_codec ri_video_codec;

/* Writes a new list into list and gives 0, or gives -1. */
int ri_get_video_decoder_list(ri_resource_list **list);
void ri_free_video_decoder_list(ri_resource_list *list);

/* Moves the cursor of the list and gives the decoder there, or NULL at the end. */
ri_video_decoder *ri_vdec_list_get_first(ri_resource_list *list);
ri_video_decoder *ri_vdec_list_get_next(ri_resource_list *list);

/* Gives the device ID of the decoder, or -1. */
int ri_vdec_get_id(ri_video_decoder *decoder);

/* Moves the cursor of the decoder and gives the codec there, or NULL at the end. */
ri_video_codec *ri_vdec_get_codec_first(ri_video_decoder *decoder);
ri_video_codec *ri_vdec_get_codec_next(ri_video_decoder *decoder);

/* The name of the codec, for example "HEVC". The list owns the text. */
const char *ri_vcodec_get_name(ri_video_codec *codec);

/* Writes the largest size of a frame and the frame rate at that size, and gives 0, or gives -1. */
int ri_vcodec_get_max_resolution(ri_video_codec *codec, int *width, int *height, int *framerate);

/* Gives the resource category of a stream, or -1 when no decoder has it. Also in Tizen 5.0. sampling_format 1 is 4:2:0. */
int ri_get_video_category_id(const char *codec, int color_depth, int width, int framerate, int sampling_format);
