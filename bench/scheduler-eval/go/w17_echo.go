// w17: request and reply over loopback TCP. One goroutine per connection serves, one per connection asks:
// send 64 bytes, read them back, `rounds` times. `mix` puts one hog per thread beside 16 connections, which
// pause for 1 ms before each request.
package main

import (
	"encoding/binary"
	"fmt"
	"io"
	"net"
	"strconv"
	"sync"
	"time"
)

const (
	w17Bytes     = 64
	w17Requests  = 200_000
	w17MixConns  = 16
	w17MixRounds = 100
	w17HogSteps  = 150_000_000
	w17MixPause  = time.Millisecond
)

type echoOut struct {
	t    tally
	lags []uint64
	end  uint64
}

func w17Serve(c net.Conn) {
	defer c.Close()
	buf := make([]byte, 4096)
	for {
		n, err := c.Read(buf)
		if err != nil {
			return
		}
		if _, err := c.Write(buf[:n]); err != nil {
			return
		}
	}
}

func w17Accept(l net.Listener, conns uint64) {
	var wg sync.WaitGroup
	for i := uint64(0); i < conns; i++ {
		c, err := l.Accept()
		if err != nil {
			break
		}
		wg.Add(1)
		go func(c net.Conn) {
			defer wg.Done()
			w17Serve(c)
		}(c)
	}
	l.Close()
	wg.Wait()
}

func w17Ask(i uint64, addr string, rounds uint64, pause time.Duration, o *echoOut) {
	o.lags = make([]uint64, 0, rounds)
	c, err := net.Dial("tcp4", addr)
	if err != nil {
		return
	}
	defer c.Close()
	out, back := make([]byte, w17Bytes), make([]byte, w17Bytes)
	for r := uint64(0); r < rounds; r++ {
		for k := uint64(0); k < w17Bytes/8; k++ {
			binary.LittleEndian.PutUint64(out[k*8:], mix(i<<32|r<<3|k))
		}
		if pause != 0 {
			time.Sleep(pause)
		}
		at := nowNs()
		if _, err := c.Write(out); err != nil {
			return
		}
		if _, err := io.ReadFull(c, back); err != nil {
			return
		}
		o.lags = append(o.lags, nowNs()-at)
		var v uint64
		for k := 0; k < w17Bytes/8; k++ {
			v = fold(v, binary.LittleEndian.Uint64(back[k*8:]))
		}
		o.t.add(v)
	}
	o.end = nowNs()
}

func w17Echo(threads int, arg string) string {
	conns, hogs := uint64(256), uint64(0)
	if v, err := strconv.ParseUint(arg, 10, 64); err == nil && v > 0 {
		conns = v
	}
	rounds, pause := max(w17Requests/conns, 1), time.Duration(0)
	if arg == "mix" {
		conns, rounds, hogs, pause = w17MixConns, w17MixRounds, uint64(threads), w17MixPause
	}
	l, err := net.Listen("tcp4", "127.0.0.1:0")
	if err != nil {
		panic(err)
	}
	addr := l.Addr().String()
	outs, hogOut := make([]echoOut, conns), make([]uint64, hogs)
	region := regionBegin()
	var wg sync.WaitGroup
	wg.Add(int(hogs + 1 + conns))
	for h := range hogOut {
		go func(h int) {
			defer wg.Done()
			hogOut[h] = spin(1000+uint64(h), w17HogSteps)
		}(h)
	}
	go func() {
		defer wg.Done()
		w17Accept(l, conns)
	}()
	for i := range outs {
		go func(i int) {
			defer wg.Done()
			w17Ask(uint64(i), addr, rounds, pause, &outs[i])
		}(i)
	}
	wg.Wait()
	took := region.end()
	var t tally
	var end uint64
	lags := make([]uint64, 0, conns*rounds)
	for _, o := range outs {
		t.merge(o.t)
		lags = append(lags, o.lags...)
		end = max(end, o.end)
	}
	for _, v := range hogOut {
		t.add(v)
	}
	if t.count != conns*rounds+hogs {
		return fmt.Sprintf("status=ERROR conns=%d answered=%d %s checksum=0", conns, t.count, took.fields())
	}
	sortU64(lags)
	return fmt.Sprintf("status=OK conns=%d requests=%d hogs=%d served_ns=%d p50_ns=%d p99_ns=%d max_ns=%d %s checksum=%d",
		conns, conns*rounds, hogs, end-region.wall, pct(lags, 50), pct(lags, 99), pct(lags, 100), took.fields(), t.checksum())
}
