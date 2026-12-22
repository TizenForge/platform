/* tizenforge declares this function of libesplusplayer.so, which no header of the devel package declares. */

/* Gives the number of the video frames that the decoder put out since the prepare. */
int esplusplayer_get_decoded_video_frame_count(esplusplayer_handle handle, uint64_t *frames);
