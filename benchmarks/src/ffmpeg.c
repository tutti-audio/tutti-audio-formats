// Decodes a file in memory with the libraries of FFmpeg, on one thread.

#include <libavcodec/avcodec.h>
#include <libavformat/avformat.h>
#include <libavutil/avutil.h>
#include <math.h>
#include <string.h>
#include <time.h>

typedef struct {
    const uint8_t *bytes;
    int64_t len;
    int64_t position;
} File;

typedef struct {
    File file;
    AVFormatContext *format;
    AVIOContext *io;
    AVCodecContext *codec;
    AVPacket *packet;
    AVFrame *frame;
    int stream;
} Reference;

// Receives interleaved samples between -1 and 1.
typedef void (*Append)(void *context, const double *samples, size_t len);

static int read_file(void *context, uint8_t *bytes, int len) {
    File *file = context;
    int64_t rest = file->len - file->position;
    if (rest <= 0) return AVERROR_EOF;
    if (len > rest) len = (int)rest;
    memcpy(bytes, file->bytes + file->position, len);
    file->position += len;
    return len;
}

static int64_t seek_file(void *context, int64_t offset, int origin) {
    File *file = context;
    if (origin & AVSEEK_SIZE) return file->len;
    origin &= ~AVSEEK_FORCE;
    if (origin == SEEK_CUR) offset += file->position;
    if (origin == SEEK_END) offset += file->len;
    if (offset < 0 || offset > file->len) return AVERROR(EINVAL);
    return file->position = offset;
}

void reference_close(Reference *reference) {
    if (!reference) return;
    av_frame_free(&reference->frame);
    av_packet_free(&reference->packet);
    avcodec_free_context(&reference->codec);
    avformat_close_input(&reference->format);
    if (reference->io) av_freep(&reference->io->buffer);
    avio_context_free(&reference->io);
    av_free(reference);
}

// Returns null if the file cannot be opened. `bytes` must be valid until the reference is closed.
Reference *reference_open(const uint8_t *bytes, size_t len, int *channels, int *sample_rate) {
    av_log_set_level(AV_LOG_QUIET);
    Reference *reference = av_mallocz(sizeof(*reference));
    if (!reference) return NULL;
    reference->file = (File){bytes, (int64_t)len, 0};
    const int buffer_len = 1 << 15;
    uint8_t *buffer = av_malloc(buffer_len);
    if (!buffer) goto fail;
    reference->io = avio_alloc_context(buffer, buffer_len, 0, &reference->file, read_file, NULL, seek_file);
    if (!reference->io) av_free(buffer);
    reference->format = avformat_alloc_context();
    if (!reference->io || !reference->format) goto fail;
    reference->format->pb = reference->io;
    if (avformat_open_input(&reference->format, NULL, NULL, NULL) < 0) goto fail;
    if (avformat_find_stream_info(reference->format, NULL) < 0) goto fail;
    const AVCodec *codec = NULL;
    reference->stream = av_find_best_stream(reference->format, AVMEDIA_TYPE_AUDIO, -1, -1, &codec, 0);
    if (reference->stream < 0 || !codec) goto fail;
    // By default, these layers are decoded to 16-bit samples.
    if (codec->id == AV_CODEC_ID_MP2) codec = avcodec_find_decoder_by_name("mp2float");
    if (codec && codec->id == AV_CODEC_ID_MP1) codec = avcodec_find_decoder_by_name("mp1float");
    if (!codec) goto fail;
    AVStream *stream = reference->format->streams[reference->stream];
    reference->codec = avcodec_alloc_context3(codec);
    if (!reference->codec) goto fail;
    if (avcodec_parameters_to_context(reference->codec, stream->codecpar) < 0) goto fail;
    reference->codec->pkt_timebase = stream->time_base;
    reference->codec->thread_count = 1;
    // Not checked by default, but by the decoders that this one is compared with.
    reference->codec->err_recognition |= AV_EF_CRCCHECK;
    if (avcodec_open2(reference->codec, codec, NULL) < 0) goto fail;
    reference->packet = av_packet_alloc();
    reference->frame = av_frame_alloc();
    if (!reference->packet || !reference->frame) goto fail;
    *channels = reference->codec->ch_layout.nb_channels;
    *sample_rate = reference->codec->sample_rate;
    return reference;
fail:
    reference_close(reference);
    return NULL;
}

static double read_sample(const AVFrame *frame, int index, int channel) {
    enum AVSampleFormat format = frame->format;
    int channels = frame->ch_layout.nb_channels;
    int is_planar = av_sample_fmt_is_planar(format);
    const uint8_t *data = frame->extended_data[is_planar ? channel : 0];
    size_t position = is_planar ? (size_t)index : (size_t)index * channels + channel;
    switch (av_get_packed_sample_fmt(format)) {
        case AV_SAMPLE_FMT_U8: return (data[position] - 128) / 128.0;
        case AV_SAMPLE_FMT_S16: return ((const int16_t *)data)[position] / 32768.0;
        case AV_SAMPLE_FMT_S32: return ((const int32_t *)data)[position] / 2147483648.0;
        case AV_SAMPLE_FMT_FLT: return ((const float *)data)[position];
        case AV_SAMPLE_FMT_DBL: return ((const double *)data)[position];
        default: return NAN;
    }
}

static int receive_frames(Reference *reference, int64_t *frames, Append append, void *context) {
    for (;;) {
        int result = avcodec_receive_frame(reference->codec, reference->frame);
        if (result < 0) return result == AVERROR(EAGAIN) || result == AVERROR_EOF ? 0 : result;
        const AVFrame *frame = reference->frame;
        *frames += frame->nb_samples;
        if (append) {
            int channels = frame->ch_layout.nb_channels;
            size_t len = (size_t)frame->nb_samples * channels;
            double *samples = av_malloc_array(len, sizeof(*samples));
            if (!samples) return AVERROR(ENOMEM);
            for (size_t i = 0; i < len; i++) samples[i] = read_sample(frame, (int)(i / channels), (int)(i % channels));
            append(context, samples, len);
            av_free(samples);
        }
        av_frame_unref(reference->frame);
    }
}

// Decodes the rest of the file, and returns the number of frames. Without `append`, the samples stay
// in the buffers of FFmpeg. Errors are counted, and decoding continues.
int64_t reference_decode(Reference *reference, Append append, void *context, int64_t *errors) {
    int64_t frames = 0;
    *errors = 0;
    int result;
    while ((result = av_read_frame(reference->format, reference->packet)) >= 0) {
        if (reference->packet->stream_index == reference->stream) {
            *errors += avcodec_send_packet(reference->codec, reference->packet) < 0;
            *errors += receive_frames(reference, &frames, append, context) < 0;
        }
        av_packet_unref(reference->packet);
    }
    *errors += result != AVERROR_EOF;
    avcodec_send_packet(reference->codec, NULL);
    *errors += receive_frames(reference, &frames, append, context) < 0;
    return frames;
}

const char *reference_codec_name(const Reference *reference) { return reference->codec->codec->name; }

const char *reference_version(void) { return av_version_info(); }

// Returns the processor time of this thread in seconds.
double reference_thread_time(void) {
    struct timespec time;
    clock_gettime(CLOCK_THREAD_CPUTIME_ID, &time);
    return (double)time.tv_sec + (double)time.tv_nsec * 1e-9;
}
