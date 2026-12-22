/* tizenforge declares this function of libmenu-util.so.0, a private C++ library of the TV without a header. The signature
 * comes from the library of the S90C. */

/* Writes the text that the Samsung menu shows for the disabled item `id`, at most 511 bytes and a zero. Reads the vconf keys
 * and the picture settings of the TV for it. The buffer must have only zeros. Gives a bool without a use. */
int _ZN9CMenuUtil17GetDisableMessageEPKcPc(const char *id, char *text);
