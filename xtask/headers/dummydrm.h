/* tizenforge declares these functions of libdummydrm.so.0, a private library of the TV without a header. The signatures
 * come from the libraries of a Tizen 4.0 TV and of the S90C. */

typedef struct dummydrm_client dummydrm_client;

/* Connects to the TrustZone. Any app can call it. Gives null after an error. */
dummydrm_client *dummydrm_client_create(void);

/* Copies clear data into the TrustZone. release_handle of libdrmdecrypt frees the handle. Gives 0, 1 or -1. */
int dummydrm_client_decrypt(dummydrm_client *client, const void *data, int size, unsigned int *handle);

/* Closes the connection. The handles stay. Gives 0, or -1. */
int dummydrm_client_destroy(dummydrm_client **client);
