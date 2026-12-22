/* tizenforge declares these functions of libdrmdecrypt.so.0, a private library of the TV without a header. The
 * signatures come from the library of the S90C. */

/* A decrypted packet in the memory of the TrustZone. An app can give it to the player, but cannot read it. */
typedef struct {
  unsigned int handle;
  unsigned int size;
  int secure;
} drm_secure_handle;

typedef struct {
  unsigned int clear;
  unsigned int encrypted;
} drm_subsample;

typedef struct {
  unsigned int count;
  const drm_subsample *subsamples;
} drm_subsample_list;

typedef struct {
  /* 1 is AES-CTR. */
  int algorithm;
  /* 1 is a packet with a drm_subsample_list. */
  int format;
  int phase;
  _Bool use_out_buffer;
  const unsigned char *key_id;
  unsigned int key_id_length;
  const unsigned char *data;
  unsigned int length;
  unsigned char *out;
  unsigned int out_length;
  const unsigned char *iv;
  unsigned int iv_length;
  const drm_subsample_list *subsamples;
  const void *split;
} drm_cipher_data;

/* Decrypts with a decryptor of eme::IEME. It can set *handle to its own malloc allocation. Gives 0, or 2 when busy. */
int eme_decryptarray(void *decryptor, const drm_cipher_data *const *packets, int count, const void *extra,
                     unsigned int extra_length, drm_secure_handle **handle);

/* Frees a handle that no player took. Any process with access to the TrustZone can call it. Gives 0, or -1. */
int release_handle(drm_secure_handle *handle);
