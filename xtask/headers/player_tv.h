/* tizenforge declares these functions of libcapi-media-player.so.0, which the devel headers omit. */

/* Shows the video in an area of the window with the Wayland resource ID surface_id. The order is height, width, x, y. */
int player_set_display_webapp(player_h player, player_display_type_e type, unsigned int surface_id, int height, int width, int x, int y);

/* S90C player_product.c, MUSE request 115 writes four signed integers in x, y, w, h order. */
int player_get_display_dst_roi(player_h player, int *x, int *y, int *width, int *height);

/* S90C player_product.c. With the type 23, value is a string that the HLS engine adds to the URI, for example
 * "|BITRATES=1~150000". Call it before the preparation. The type 8, a fixed bandwidth, has no effect on the S90C. */
int player_set_adaptive_streaming_info(player_h player, void *value, int type);

/* Turns a stream of a player with media packets on or off. The other stream continues. */
int player_activate_stream(player_h player, player_stream_type_e type);
int player_deactivate_stream(player_h player, player_stream_type_e type);
