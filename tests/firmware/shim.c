/* The factory library reads the settings of the TV from shared memory. Here each setting is 0. */
int factory_get_data(int key, int *value)
{
	(void)key;
	*value = 0;
	return 1;
}

/* The source of protected packets waits until the TrustZone answers. */
unsigned TEEC_InitializeContext(const char *name, void *context)
{
	(void)name;
	(void)context;
	return 0;
}

unsigned TEEC_OpenSession(void *context, void *session, const void *destination, unsigned method, const void *data, void *operation, unsigned *origin)
{
	(void)context;
	(void)session;
	(void)destination;
	(void)method;
	(void)data;
	(void)operation;
	(void)origin;
	return 0;
}
