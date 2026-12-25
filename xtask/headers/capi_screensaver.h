/* tizenforge declares these functions of libcapi-screensaver.so, a private library of the TV without a header. In Tizen 3.0
 * they write a vconf key that the screen saver reads, and the media player of the TV calls them. Since Tizen 4.0 they need the
 * window library of the TV, and tizenforge-window sends the Wayland requests without them. Each function gives 0, or an
 * error. */

/* Ends a screen saver that is on, and restarts its timer. */
int screensaver_reset(void);
/* Restarts the timer of the screen saver. A screen saver that is on stays on. */
int screensaver_reset_timeout(void);
