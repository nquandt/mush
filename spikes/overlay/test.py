"""TCP and UDP test between two machines. server <addr> <port> | client <addr> <port> <seconds>"""
import socket, sys, threading, time

role, addr, port = sys.argv[1], sys.argv[2], int(sys.argv[3])
fam = socket.AF_INET6 if ":" in addr else socket.AF_INET

if role == "server":
    s = socket.socket(fam, socket.SOCK_STREAM)
    s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    s.bind((addr, port))
    s.listen()

    def one(c):
        kind = c.recv(1)
        if kind == b"E":
            c.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
            while d := c.recv(64):
                c.sendall(d)
        else:
            n = 0
            while d := c.recv(1 << 18):
                n += len(d)
            c.sendall(str(n).encode())
        c.close()

    while True:
        threading.Thread(target=one, args=(s.accept()[0],), daemon=True).start()

secs = float(sys.argv[4])


def dial(kind):
    c = socket.create_connection((addr, port), 10)
    c.sendall(kind)
    return c


def times(n, gap):
    c = dial(b"E")
    c.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
    out = []
    for _ in range(n):
        t = time.perf_counter()
        c.sendall(b"x")
        c.recv(64)
        out.append((time.perf_counter() - t) * 1000)
        time.sleep(gap)
    out.sort()
    return f"middle {out[len(out) // 2]:.2f} ms, slowest {out[-1]:.2f} ms"


print("small request, no load:  ", times(200, 0.005))
res = {}


def load():
    c = dial(b"L")
    block, t = bytes(1 << 18), time.perf_counter()
    while time.perf_counter() - t < secs:
        c.sendall(block)
    c.shutdown(socket.SHUT_WR)
    n = int(c.recv(64))
    res["speed"] = n / (time.perf_counter() - t) / 1e6


th = threading.Thread(target=load)
th.start()
time.sleep(0.5)
print("small request, full load:", times(int((secs - 1.5) / 0.02), 0.005))
th.join()
print(f"one TCP stream:           {res['speed']:.1f} MB/s")
