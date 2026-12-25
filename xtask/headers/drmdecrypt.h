/* tizenforge declares these functions of libdrmdecrypt.so.0, a private library of the TV without a header. The
 * signatures come from the library of the S90C, and the fields of drm_cipher_data from its Tizen.TV.Security.dll. */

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
  /* The pattern of the scheme cbcs, in blocks of 16 bytes. The other schemes have no pattern. */
  _Bool use_pattern;
  unsigned int crypt_byte_block;
  unsigned int skip_byte_block;
} drm_cipher_data;

/* Decrypts with a decryptor of eme::IEME. It can set *handle to its own malloc allocation. Gives 0, or 2 when busy. */
int eme_decryptarray(void *decryptor, const drm_cipher_data *const *packets, int count, const void *extra,
                     unsigned int extra_length, drm_secure_handle **handle);

/* The size of drm_cipher_data in the library. Tizen 4.0 to 5.5 do not have this function. */
int get_size_of_msd_cipher_param_s(void);

/* Frees a handle that no player took. Any process with access to the TrustZone can call it. Gives 0, or -1. */
int release_handle(drm_secure_handle *handle);
