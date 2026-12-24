/* The locks of CAudioOutput in the libcapi-media-audio-io.so.0 of Tizen 5.0. A write checks the state, takes the stream
 * lock and waits for space without a limit. The other calls take the same lock. A stream of 8000 Hz has a sound server
 * that takes no samples. */
#include <pthread.h>
#include <stdlib.h>
#include <unistd.h>

enum { IDLE, RUNNING, PAUSED };
enum { INVALID_STATE = -26214395, BUFFER_BYTES = 9600, TICK_US = 5000 };

struct output {
	pthread_mutex_t stream, buffer;
	pthread_cond_t space;
	pthread_t server;
	int bytes_per_tick, state, corked, end;
	unsigned filled;
};

static void *serve(void *data)
{
	struct output *o = data;
	for (;;) {
		usleep(TICK_US);
		pthread_mutex_lock(&o->buffer);
		int end = o->end;
		if (!o->corked && o->bytes_per_tick) {
			o->filled -= o->filled < (unsigned)o->bytes_per_tick ? o->filled : (unsigned)o->bytes_per_tick;
			pthread_cond_signal(&o->space);
		}
		pthread_mutex_unlock(&o->buffer);
		if (end)
			return NULL;
	}
}

static int state(struct output *o)
{
	return __atomic_load_n(&o->state, __ATOMIC_SEQ_CST);
}

static int cork(struct output *o, int from, int to)
{
	if (state(o) != from)
		return INVALID_STATE;
	pthread_mutex_lock(&o->stream);
	pthread_mutex_lock(&o->buffer);
	o->corked = to != RUNNING;
	pthread_mutex_unlock(&o->buffer);
	pthread_mutex_unlock(&o->stream);
	/* The library sets the state after it releases the lock. */
	usleep(1000);
	__atomic_store_n(&o->state, to, __ATOMIC_SEQ_CST);
	return 0;
}

int audio_out_create_new(int rate, int channel, int type, struct output **out)
{
	struct output *o = calloc(1, sizeof(*o));
	(void)channel;
	(void)type;
	o->bytes_per_tick = rate == 8000 ? 0 : (int)((long long)rate * 4 * TICK_US / 1000000);
	o->corked = 1;
	pthread_mutex_init(&o->stream, NULL);
	pthread_mutex_init(&o->buffer, NULL);
	pthread_cond_init(&o->space, NULL);
	pthread_create(&o->server, NULL, serve, o);
	*out = o;
	return 0;
}

int audio_out_prepare(struct output *o) { return cork(o, IDLE, RUNNING); }
int audio_out_pause(struct output *o) { return cork(o, RUNNING, PAUSED); }
int audio_out_resume(struct output *o) { return cork(o, PAUSED, RUNNING); }

int audio_out_flush(struct output *o)
{
	if (state(o) == IDLE)
		return INVALID_STATE;
	pthread_mutex_lock(&o->stream);
	pthread_mutex_lock(&o->buffer);
	o->filled = 0;
	pthread_mutex_unlock(&o->buffer);
	pthread_mutex_unlock(&o->stream);
	return 0;
}

int audio_out_unprepare(struct output *o)
{
	audio_out_flush(o);
	return cork(o, state(o), IDLE);
}

int audio_out_destroy(struct output *o)
{
	pthread_mutex_lock(&o->buffer);
	o->end = 1;
	pthread_mutex_unlock(&o->buffer);
	pthread_join(o->server, NULL);
	free(o);
	return 0;
}

int audio_out_write(struct output *o, void *samples, unsigned length)
{
	unsigned rest = length;
	(void)samples;
	if (state(o) != RUNNING)
		return INVALID_STATE;
	pthread_mutex_lock(&o->stream);
	pthread_mutex_lock(&o->buffer);
	while (rest) {
		while (o->filled == BUFFER_BYTES)
			pthread_cond_wait(&o->space, &o->buffer);
		unsigned part = BUFFER_BYTES - o->filled < rest ? BUFFER_BYTES - o->filled : rest;
		o->filled += part;
		rest -= part;
	}
	pthread_mutex_unlock(&o->buffer);
	pthread_mutex_unlock(&o->stream);
	return (int)length;
}
