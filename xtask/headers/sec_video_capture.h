/* tizenforge declares these functions of libsec-video-capture.so.0, a private library of the TV without a header. The
 * signatures come from the library of the S90C. */

typedef struct {
  /* The sizes of the two buffers of the caller in bytes. */
  int y_size;
  int c_size;
  /* The size of the picture that the call wrote. */
  int width;
  int height;
  unsigned char *y;
  /* One pair of Cr and Cb for each sample, without padding. */
  unsigned char *c;
  /* 0 is YUV 4:2:0, 1 is YUV 4:2:2, 2 is YUV 4:4:4. */
  int format;
  int secured;
  int mode_3d;
  int reserved[16];
} secvideo_capture_info;

/* Writes the main video without the graphics and its position on the display. Gives 0, or -4 for protected video. */
int secvideo_api_capture_video_main(int width, int height, secvideo_capture_info *info);

/* Writes the display without the graphics. Gives the same values. */
int secvideo_api_capture_screen_video_only(int width, int height, secvideo_capture_info *info);
