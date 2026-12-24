// w17: request and reply over loopback TCP. One thread per connection serves, one per connection asks: send
// 64 bytes, read them back, `rounds` times. `mix` puts one hog per thread beside 16 connections, which pause for
// 1 ms before each request.
#include "common.h"

#include <arpa/inet.h>
#include <netinet/in.h>
#include <netinet/tcp.h>
#include <sys/socket.h>
#include <unistd.h>

enum { WORDS = 8, REQUESTS = 200000, MIX_CONNS = 16, MIX_ROUNDS = 100 };
#define MIX_PAUSE_NS 1000000ull
#define HOG_STEPS 150000000ull

typedef struct {
    pthread_t thread;
    uint64_t i, rounds, pause, sum, xorv, count, end, *lags;
    const struct sockaddr_in *addr;
} ask_t;
typedef struct { pthread_t thread; uint64_t h, value; } hog_t;
typedef struct { pthread_t thread; int fd; } serve_t;
typedef struct { int listener; uint64_t conns; } accept_t;

static int send_all(int fd, const void *buf, size_t n) {
    for (size_t at = 0; at < n;) {
        ssize_t k = send(fd, (const char *)buf + at, n - at, MSG_NOSIGNAL);
        if (k < 0 && errno == EINTR) continue;
        if (k <= 0) return 0;
        at += (size_t)k;
    }
    return 1;
}

static void *hog(void *p) {
    hog_t *a = p;
    a->value = spin(1000 + a->h, HOG_STEPS);
    return NULL;
}

static void *serve(void *p) {
    serve_t *a = p;
    char buf[4096];
    for (;;) {
        ssize_t n = recv(a->fd, buf, sizeof buf, 0);
        if (n < 0 && errno == EINTR) continue;
        if (n <= 0 || !send_all(a->fd, buf, (size_t)n)) break;
    }
    close(a->fd);
    return NULL;
}

static void *accept_all(void *p) {
    accept_t *a = p;
    serve_t *jobs = calloc(a->conns, sizeof *jobs);
    if (!jobs) die("calloc");
    uint64_t n = 0;
    while (n < a->conns) {
        int fd = accept(a->listener, NULL, NULL), one = 1;
        if (fd < 0) {
            if (errno == EINTR) continue;
            break;
        }
        setsockopt(fd, IPPROTO_TCP, TCP_NODELAY, &one, sizeof one);
        jobs[n].fd = fd;
        spawn(&jobs[n].thread, serve, &jobs[n]);
        n++;
    }
    close(a->listener);
    for (uint64_t i = 0; i < n; i++) pthread_join(jobs[i].thread, NULL);
    free(jobs);
    return NULL;
}

static void *ask(void *p) {
    ask_t *a = p;
    int fd = socket(AF_INET, SOCK_STREAM, 0), one = 1;
    if (fd < 0) return NULL;
    if (connect(fd, (const struct sockaddr *)a->addr, sizeof *a->addr) != 0) goto out;
    setsockopt(fd, IPPROTO_TCP, TCP_NODELAY, &one, sizeof one);
    for (uint64_t r = 0; r < a->rounds; r++) {
        uint64_t out[WORDS], back[WORDS], v = 0;
        for (uint64_t k = 0; k < WORDS; k++) out[k] = mix(a->i << 32 | r << 3 | k);
        if (a->pause) sleep_ns(a->pause);
        uint64_t at = now_ns();
        if (!send_all(fd, out, sizeof out)) goto out;
        ssize_t n;
        do n = recv(fd, back, sizeof back, MSG_WAITALL); while (n < 0 && errno == EINTR);
        if (n != sizeof back) goto out;
        a->lags[r] = now_ns() - at;
        for (int k = 0; k < WORDS; k++) v = fold(v, back[k]);
        a->sum += v; a->xorv ^= mix(v); a->count++;
    }
    a->end = now_ns();
out:
    close(fd);
    return NULL;
}

int w17_echo(int threads, const char *arg) {
    int mixed = !strcmp(arg, "mix");
    uint64_t conns = mixed ? MIX_CONNS : strtoull(arg, NULL, 10), hogs = mixed ? (uint64_t)threads : 0;
    if (!conns) conns = 256;
    uint64_t rounds = mixed ? MIX_ROUNDS : REQUESTS / conns, total;
    if (!rounds) rounds = 1;
    total = conns * rounds;
    struct sockaddr_in addr = {.sin_family = AF_INET, .sin_addr.s_addr = htonl(INADDR_LOOPBACK)};
    socklen_t len = sizeof addr;
    accept_t acceptor = {socket(AF_INET, SOCK_STREAM, 0), conns};
    if (acceptor.listener < 0 || bind(acceptor.listener, (struct sockaddr *)&addr, len) || listen(acceptor.listener, 4096)
        || getsockname(acceptor.listener, (struct sockaddr *)&addr, &len)) die("listen");
    ask_t *asks = calloc(conns, sizeof *asks);
    hog_t *hog_jobs = calloc(hogs + 1, sizeof *hog_jobs);
    uint64_t *lags = malloc(total * sizeof *lags);
    if (!asks || !hog_jobs || !lags) die("malloc");
    pthread_t accepting;
    span_t region = region_begin();
    for (uint64_t h = 0; h < hogs; h++) { hog_jobs[h].h = h; spawn(&hog_jobs[h].thread, hog, &hog_jobs[h]); }
    spawn(&accepting, accept_all, &acceptor);
    for (uint64_t i = 0; i < conns; i++) {
        asks[i].i = i; asks[i].rounds = rounds; asks[i].pause = mixed ? MIX_PAUSE_NS : 0; asks[i].addr = &addr; asks[i].lags = lags + i * rounds;
        spawn(&asks[i].thread, ask, &asks[i]);
    }
    uint64_t sum = 0, xorv = 0, count = 0, end = region.wall;
    for (uint64_t i = 0; i < conns; i++) {
        pthread_join(asks[i].thread, NULL);
        sum += asks[i].sum; xorv ^= asks[i].xorv; count += asks[i].count;
        if (asks[i].end > end) end = asks[i].end;
    }
    pthread_join(accepting, NULL);
    for (uint64_t h = 0; h < hogs; h++) {
        pthread_join(hog_jobs[h].thread, NULL);
        sum += hog_jobs[h].value; xorv ^= mix(hog_jobs[h].value); count++;
    }
    span_t took = region_end(region);
    printf("RESULT workload=w17 runtime=pthreads threads=%d status=%s conns=%" PRIu64, threads, count == total + hogs ? "OK" : "ERROR", conns);
    if (count != total + hogs) {
        printf(" answered=%" PRIu64 " elapsed_ns=%" PRIu64 " cpu_ns=%" PRIu64 " checksum=0\n", count, took.wall, took.cpu);
        return 0;
    }
    sort_u64(lags, total);
    printf(" requests=%" PRIu64 " hogs=%" PRIu64 " served_ns=%" PRIu64 " p50_ns=%" PRIu64 " p99_ns=%" PRIu64 " max_ns=%" PRIu64
           " elapsed_ns=%" PRIu64 " cpu_ns=%" PRIu64 " checksum=%" PRIu64 "\n",
           total, hogs, end - region.wall, pct(lags, total, 50), pct(lags, total, 99), pct(lags, total, 100),
           took.wall, took.cpu, mix(sum ^ mix(xorv ^ count)));
    free(asks); free(hog_jobs); free(lags);
    return 0;
}
