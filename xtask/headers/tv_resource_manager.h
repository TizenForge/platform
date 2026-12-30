/* tizenforge declares these functions of libtv-resource-manager.so.1, a private library of the TV. The firmware of the
 * public Tizen 9.0 and 10.0 emulators has its header rm_type.h, and the library has the same functions since Tizen 3.0. */

#define RM_REQUEST_RESOURCE_MAX 10

/* The category of a video decoder. */
#define RM_CATEGORY_VIDEO_DECODER 3
/* The category of a second video decoder, for a picture in a picture. */
#define RM_CATEGORY_VIDEO_DECODER_SUB 20
/* The category of the audio decoder. */
#define RM_CATEGORY_AUDIO_DECODER 1
/* The category of the audio decoder that gives its sound directly to the output. */
#define RM_CATEGORY_AUDIO_DECODER_PRIMARY 13

/* The state of a resource that no other app shares. */
#define RM_STATE_EXCLUSIVE 2

/* A request for resources. An option is a category ID of libtv-resource-information. */
typedef struct {
	int request_num;
	int category_id[RM_REQUEST_RESOURCE_MAX];
	int category_option[RM_REQUEST_RESOURCE_MAX];
	int state[RM_REQUEST_RESOURCE_MAX];
	char *device_node[RM_REQUEST_RESOURCE_MAX];
} rm_category_request_s;

/* The resources that the manager gave. The caller frees each text with free. */
typedef struct {
	int allocated_num;
	int device_id[RM_REQUEST_RESOURCE_MAX];
	char *device_node[RM_REQUEST_RESOURCE_MAX];
	char *omx_comp_name[RM_REQUEST_RESOURCE_MAX];
	int error_type;
	char device_name[RM_REQUEST_RESOURCE_MAX][128];
} rm_device_return_s;

/* Resources that the caller gives back, or that another app gets. */
typedef struct {
	int request_num;
	int device_id[RM_REQUEST_RESOURCE_MAX];
	int option[RM_REQUEST_RESOURCE_MAX];
} rm_device_request_s;

typedef struct rm_consumer_info rm_consumer_info;

/* The library calls this function on its own thread when another app gets the resources. The app must release them with
 * rm_deallocate_resources. The manager ignores the result, and it ends the process after 4 seconds without a release. */
typedef int (*rm_resource_cb)(int handle, int event, rm_device_request_s *info, void *data);

/* Writes a new handle into handle. Each function gives 0, or an error. consumer_info can be NULL. */
int rm_register(rm_resource_cb cb, void *data, int *handle, rm_consumer_info *consumer_info);
int rm_unregister(int handle);
/* The function only reads app_id. */
int rm_set_app_id(int handle, char *app_id);
int rm_allocate_resources(int handle, const rm_category_request_s *requests, rm_device_return_s *return_devices);
int rm_deallocate_resources(int handle, rm_device_request_s *requests);
