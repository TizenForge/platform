/* The factory library reads the settings of the TV from shared memory. Here each setting is 0. */
int factory_get_data(int key, int *value)
{
	(void)key;
	*value = 0;
	return 1;
}
