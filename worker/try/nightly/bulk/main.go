// Command bulk is the network stage's HTTP server inside its inside part's server machine: a server that is never
// the limit of what it measures (every connection on its own goroutine, no hashing, no per-byte work).
//
//	bulk [ADDRESS]   (":8081" unless given)
//
// GET /bytes/N streams N bytes; PUT or POST /sink reads the whole body and answers how many bytes it read; GET
// /received answers how many bytes every /sink has read so far, counted as they arrive, so that an upload is
// measured where it lands and not by what its sender has handed to its socket. The standard library only: the
// nightly builds it from this source on its own machine, nothing fetched.
package main

import (
	"fmt"
	"io"
	"net/http"
	"os"
	"strconv"
	"strings"
	"sync/atomic"
)

var block = make([]byte, 1<<20)

var received atomic.Int64

type counted struct{}

func (counted) Write(p []byte) (int, error) {
	received.Add(int64(len(p)))
	return len(p), nil
}

func bytesOf(w http.ResponseWriter, r *http.Request) {
	n, err := strconv.ParseInt(strings.TrimPrefix(r.URL.Path, "/bytes/"), 10, 64)
	if err != nil || n < 0 {
		http.Error(w, "not a number of bytes", http.StatusBadRequest)
		return
	}
	w.Header().Set("Content-Length", strconv.FormatInt(n, 10))
	w.Header().Set("Content-Type", "application/octet-stream")
	for n > 0 {
		piece := int64(len(block))
		if n < piece {
			piece = n
		}
		if _, err := w.Write(block[:piece]); err != nil {
			return
		}
		n -= piece
	}
}

func sink(w http.ResponseWriter, r *http.Request) {
	read, _ := io.Copy(counted{}, r.Body)
	fmt.Fprintf(w, "%d\n", read)
}

func receivedSoFar(w http.ResponseWriter, _ *http.Request) {
	fmt.Fprintf(w, "%d\n", received.Load())
}

func main() {
	for i := range block {
		block[i] = byte(i)
	}
	address := ":8081"
	if len(os.Args) > 1 {
		address = os.Args[1]
	}
	http.HandleFunc("/bytes/", bytesOf)
	http.HandleFunc("/sink", sink)
	http.HandleFunc("/received", receivedSoFar)
	fmt.Fprintln(os.Stderr, http.ListenAndServe(address, nil))
	os.Exit(1)
}
