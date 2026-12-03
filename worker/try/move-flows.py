"""Flows for worker/try/move-flows, the same file in every place it runs (a machine, the host that runs the
judge, the outside echo host).

  serve PORT             echo every line back, to any number of connections
  keep HOST PORT LOG     one connection: a line every 50 ms, each answer timed; a broken connection is written
                         down and made again
  ask HOST PORT LOG      a new connection every 50 ms: one line, its answer timed, closed
  both PORT HOST PORT LOG   serve PORT, and keep a connection to HOST PORT
  judge LOG FROM TO      from a LOG and a window of epoch seconds: the longest time without an answer in it,
                         and how many times the connection broke in it, as JSON

A LOG has one line per event: "ok SENT ANSWERED", "broke WHEN why", "fail WHEN why".
"""

import json
import os
import socket
import sys
import threading
import time

EVERY = 0.05


def serve(port):
    listener = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    listener.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    listener.bind(("0.0.0.0", port))
    listener.listen(64)

    def echo(connection):
        with connection:
            reader = connection.makefile("rb")
            for line in reader:
                connection.sendall(line)

    while True:
        connection, _ = listener.accept()
        connection.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
        threading.Thread(target=echo, args=(connection,), daemon=True).start()


def connect(host, port):
    connection = socket.create_connection((host, port), timeout=3)
    connection.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
    connection.setsockopt(socket.SOL_SOCKET, socket.SO_KEEPALIVE, 1)
    return connection


def keep(host, port, log):
    os.makedirs(os.path.dirname(log) or ".", exist_ok=True)
    out = open(log, "a", buffering=1)
    sequence = 0
    while True:
        try:
            connection = connect(host, port)
            connection.settimeout(30)
            reader = connection.makefile("rb")
        except OSError as error:
            out.write("fail %.3f %s\n" % (time.time(), str(error).replace(" ", "_")))
            time.sleep(EVERY)
            continue
        try:
            while True:
                sent = time.time()
                sequence += 1
                connection.sendall(b"%d\n" % sequence)
                answer = reader.readline()
                if not answer:
                    raise OSError("closed by the other side")
                out.write("ok %.3f %.3f\n" % (sent, time.time()))
                time.sleep(max(0, EVERY - (time.time() - sent)))
        except OSError as error:
            out.write("broke %.3f %s\n" % (time.time(), str(error).replace(" ", "_")))
            connection.close()


def ask(host, port, log):
    out = open(log, "a", buffering=1)
    while True:
        sent = time.time()
        try:
            with connect(host, port) as connection:
                connection.sendall(b"1\n")
                if not connection.makefile("rb").readline():
                    raise OSError("closed by the other side")
            out.write("ok %.3f %.3f\n" % (sent, time.time()))
        except OSError as error:
            out.write("fail %.3f %s\n" % (time.time(), str(error).replace(" ", "_")))
        time.sleep(max(0, EVERY - (time.time() - sent)))


def judge(log, start, end):
    last, longest, broke, failed, answers = None, 0.0, 0, 0, 0
    for line in open(log):
        words = line.split()
        if len(words) < 2:
            continue
        when = float(words[2] if words[0] == "ok" and len(words) > 2 else words[1])
        if when < start - 5:
            continue
        if when > end + 2:
            break
        if words[0] == "ok":
            if last is not None and when >= start:
                longest = max(longest, when - last)
            last = when
            answers += 1 if when >= start else 0
        elif when >= start:
            broke += words[0] == "broke"
            failed += words[0] == "fail"
    print(json.dumps({"longest_ms": int(longest * 1000), "broke": broke, "failed": failed, "answers": answers}))


if __name__ == "__main__":
    what = sys.argv[1]
    if what == "serve":
        serve(int(sys.argv[2]))
    elif what == "keep":
        keep(sys.argv[2], int(sys.argv[3]), sys.argv[4])
    elif what == "ask":
        ask(sys.argv[2], int(sys.argv[3]), sys.argv[4])
    elif what == "both":
        threading.Thread(target=serve, args=(int(sys.argv[2]),), daemon=True).start()
        keep(sys.argv[3], int(sys.argv[4]), sys.argv[5])
    elif what == "judge":
        judge(sys.argv[2], float(sys.argv[3]), float(sys.argv[4]))
