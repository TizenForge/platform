/* tizenforge declares these functions of libcapi-appfw-app-operation-tv.so.0, a private library of the TV without a
 * header. */

/* Sets the app for an operation. With `http://tizen.org/appcontrol/operation/main`, it sets the Home app. */
int app_operation_set_current_app(const char *operation, const char *app_id);

/* Gives the app for an operation, or an error when the operation has no app. The caller frees the ID with free. */
int app_operation_get_current_app(const char *operation, char **app_id);
