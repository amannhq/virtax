"""A database client for worker/try/move-pg: the Postgres wire protocol (SCRAM-SHA-256, md5 or no password), with
nothing to install. Its logs are read by move-flows.py judge.

  keep HOST PORT PASSWORD LOG   one connection: every 50 ms a write that commits, each answer timed; a broken
                                connection is written down and made again
  ask HOST PORT PASSWORD LOG    a new connection every 50 ms (signing in each time): one SELECT 1, timed, closed
  once HOST PORT PASSWORD SQL   runs SQL once and prints the rows of its first result
"""

import base64
import hashlib
import hmac
import os
import socket
import struct
import sys
import time

EVERY = 0.05
USER = b"postgres"


class Refused(Exception):
    pass


class Connection:
    def __init__(self, host, port, password, timeout=3):
        self.socket = socket.create_connection((host, port), timeout=timeout)
        self.socket.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
        self.socket.setsockopt(socket.SOL_SOCKET, socket.SO_KEEPALIVE, 1)
        self.password = password.encode()
        body = struct.pack("!i", 196608) + b"user\0" + USER + b"\0database\0postgres\0\0"
        self.socket.sendall(struct.pack("!i", len(body) + 4) + body)
        self.sign_in()

    def exact(self, count):
        data = b""
        while len(data) < count:
            more = self.socket.recv(count - len(data))
            if not more:
                raise OSError("closed by the other side")
            data += more
        return data

    def message(self):
        kind = self.exact(1)
        (length,) = struct.unpack("!i", self.exact(4))
        return kind, self.exact(length - 4)

    def send(self, kind, body):
        self.socket.sendall(kind + struct.pack("!i", len(body) + 4) + body)

    def sign_in(self):
        first = None
        while True:
            kind, body = self.message()
            if kind == b"E":
                raise Refused(body.decode(errors="replace"))
            if kind == b"Z":
                return
            if kind != b"R":
                continue
            (code,) = struct.unpack("!i", body[:4])
            if code == 0 or code == 12:
                continue
            if code == 3:
                self.send(b"p", self.password + b"\0")
            elif code == 5:
                inner = hashlib.md5(self.password + USER).hexdigest().encode()
                self.send(b"p", b"md5" + hashlib.md5(inner + body[4:8]).hexdigest().encode() + b"\0")
            elif code == 10:
                nonce = base64.b64encode(os.urandom(18))
                first = b"n=,r=" + nonce
                said = b"n,," + first
                self.send(b"p", b"SCRAM-SHA-256\0" + struct.pack("!i", len(said)) + said)
            elif code == 11:
                server = body[4:]
                fields = dict(part.split(b"=", 1) for part in server.split(b","))
                salted = hashlib.pbkdf2_hmac("sha256", self.password, base64.b64decode(fields[b"s"]), int(fields[b"i"]))
                client_key = hmac.new(salted, b"Client Key", hashlib.sha256).digest()
                stored = hashlib.sha256(client_key).digest()
                final = b"c=biws,r=" + fields[b"r"]
                signature = hmac.new(stored, first + b"," + server + b"," + final, hashlib.sha256).digest()
                proof = bytes(a ^ b for a, b in zip(client_key, signature))
                self.send(b"p", final + b",p=" + base64.b64encode(proof))
            else:
                raise Refused("a way of signing in this client does not know: %d" % code)

    def query(self, sql):
        self.send(b"Q", sql.encode() + b"\0")
        rows, failure = [], None
        while True:
            kind, body = self.message()
            if kind == b"D":
                (count,) = struct.unpack("!h", body[:2])
                at, row = 2, []
                for _ in range(count):
                    (length,) = struct.unpack("!i", body[at:at + 4])
                    at += 4
                    row.append(None if length < 0 else body[at:at + length].decode())
                    at += max(length, 0)
                rows.append(row)
            elif kind == b"E":
                failure = body.decode(errors="replace")
            elif kind == b"Z":
                if failure:
                    raise Refused(failure)
                return rows

    def close(self):
        try:
            self.send(b"X", b"")
        except OSError:
            pass
        self.socket.close()


def keep(host, port, password, log):
    out = open(log, "a", buffering=1)
    while True:
        try:
            connection = Connection(host, port, password)
            connection.socket.settimeout(30)
        except (OSError, Refused) as error:
            out.write("fail %.3f %s\n" % (time.time(), str(error).replace(" ", "_")[:200]))
            time.sleep(EVERY)
            continue
        try:
            while True:
                sent = time.time()
                connection.query("UPDATE judge SET n = n + 1 WHERE id = 1 RETURNING n")
                out.write("ok %.3f %.3f\n" % (sent, time.time()))
                time.sleep(max(0, EVERY - (time.time() - sent)))
        except (OSError, Refused) as error:
            out.write("broke %.3f %s\n" % (time.time(), str(error).replace(" ", "_")[:200]))
            connection.socket.close()


def ask(host, port, password, log):
    out = open(log, "a", buffering=1)
    while True:
        sent = time.time()
        try:
            connection = Connection(host, port, password)
            connection.query("SELECT 1")
            connection.close()
            out.write("ok %.3f %.3f\n" % (sent, time.time()))
        except (OSError, Refused) as error:
            out.write("fail %.3f %s\n" % (time.time(), str(error).replace(" ", "_")[:200]))
        time.sleep(max(0, EVERY - (time.time() - sent)))


if __name__ == "__main__":
    what, host, port, password = sys.argv[1], sys.argv[2], int(sys.argv[3]), sys.argv[4]
    if what == "keep":
        keep(host, port, password, sys.argv[5])
    elif what == "ask":
        ask(host, port, password, sys.argv[5])
    elif what == "once":
        connection = Connection(host, port, password, timeout=10)
        for row in connection.query(sys.argv[5]):
            print("\t".join("" if value is None else value for value in row))
        connection.close()
