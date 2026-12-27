/* tizenforge declares these functions of libavoc-mls.so, a private library of the TV without a header. They ask avocd for the
 * sound output. In Tizen 3.0 the library has its own file. Since Tizen 4.0 it is a link to libavoc.so. The signatures come
 * from the libraries of a Tizen 3.0 TV, of a Tizen 4.0 TV and of the S90C. Each function gives 0, or an error. */

/* The source of the sound of a player with the main decoder. */
#define AVOC_SOURCE_MULTIMEDIA 10

/* Registers a player, whose number the service gives. window is the surface of the video. On Tizen 7.0 it gives only an
 * error. */
int avoc_player_register(unsigned int window, int source, int *zone, int *player);
/* Gives the sound output of the TV to a player of avoc_player_register. */
int avoc_play_request(int player, int source);
/* Mutes the sound output of a player, or gives its sound again with mute 0. */
int avoc_audio_mute(int player, int mute);

/* Registers a player with a number that no other player has, for example its handle of the resource manager. sub is 0 for
 * the main sound output. Tizen 3.0 to 5.0 do not have this function. */
int avoc_player_register_m(unsigned int window, int source, int sub, int player);
/* Gives the sound output of the TV to a player of avoc_player_register_m. */
int avoc_play_request_m(int player, int source, int sub);

int avoc_player_unregister(int player);
