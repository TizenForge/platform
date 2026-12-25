/* tizenforge declares these functions of libavoc.so, a private library of the TV without a header. It calls avocd, the
 * service for the picture and the sound output. Each function gives 0, or an error. */

/* Give the HDR type of the video output, and whether HDR is on. The functions with _by_scaler take the index of a scaler. */
int avoc_get_hdr_type(int *type);
int avoc_get_hdr_status(int *on);
int avoc_get_hdr_type_by_scaler(int scaler, int *type);
int avoc_get_hdr_status_by_scaler(int scaler, int *on);
