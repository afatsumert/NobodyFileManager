"""Loopback-only development HTTPS server started by NobodyFileManager."""

import datetime
import errno
import functools
import http.server
import ipaddress
import os
import pathlib
import socket
import ssl
import sys
import tempfile


class LocalServer(http.server.ThreadingHTTPServer):
    allow_reuse_address = False

    def server_bind(self):
        if hasattr(socket, "SO_EXCLUSIVEADDRUSE"):
            self.socket.setsockopt(socket.SOL_SOCKET, socket.SO_EXCLUSIVEADDRUSE, 1)
        super().server_bind()


class LocalFiles(http.server.SimpleHTTPRequestHandler):
    timeout = 10.0

    def send_head(self):
        port = self.server.server_port
        if self.headers.get("Host", "").lower() not in {f"localhost:{port}", f"127.0.0.1:{port}"}:
            self.send_error(400)
            return None
        try:
            root = pathlib.Path(self.directory).resolve()
            candidate = pathlib.Path(self.translate_path(self.path)).resolve()
        except (OSError, RuntimeError, ValueError):
            self.send_error(404)
            return None
        if not candidate.is_relative_to(root):
            self.send_error(403)
            return None
        return super().send_head()


def tls_context():
    from cryptography import x509
    from cryptography.hazmat.primitives import hashes, serialization
    from cryptography.hazmat.primitives.asymmetric import rsa

    key = rsa.generate_private_key(public_exponent=65537, key_size=2048)
    name = x509.Name([x509.NameAttribute(x509.NameOID.COMMON_NAME, "localhost")])
    now = datetime.datetime.now(datetime.timezone.utc)
    cert = (
        x509.CertificateBuilder()
        .subject_name(name)
        .issuer_name(name)
        .public_key(key.public_key())
        .serial_number(x509.random_serial_number())
        .not_valid_before(now - datetime.timedelta(minutes=5))
        .not_valid_after(now + datetime.timedelta(days=1))
        .add_extension(x509.SubjectAlternativeName([
            x509.DNSName("localhost"), x509.IPAddress(ipaddress.IPv4Address("127.0.0.1")),
        ]), critical=False)
        .add_extension(x509.ExtendedKeyUsage([x509.oid.ExtendedKeyUsageOID.SERVER_AUTH]), critical=False)
        .sign(key, hashes.SHA256())
    )
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    with tempfile.TemporaryDirectory(prefix="nfm-https-") as directory:
        cert_file = pathlib.Path(directory, "localhost.pem")
        key_file = pathlib.Path(directory, "localhost-key.pem")
        cert_file.write_bytes(cert.public_bytes(serialization.Encoding.PEM))
        key_file.write_bytes(key.private_bytes(serialization.Encoding.PEM,
            serialization.PrivateFormat.PKCS8, serialization.NoEncryption()))
        context.load_cert_chain(cert_file, key_file)
    return context


def main():
    context = tls_context()
    handler = functools.partial(LocalFiles, directory=str(pathlib.Path.cwd().resolve()))
    try:
        server = LocalServer(("127.0.0.1", 8443), handler)
    except OSError as error:
        # Windows can report WSAEACCES for ports held with exclusive access.
        if error.errno != errno.EADDRINUSE and getattr(error, "winerror", None) not in {10013, 10048}:
            raise
        server = LocalServer(("127.0.0.1", 0), handler)
    with server:
        server.socket = context.wrap_socket(server.socket, server_side=True, do_handshake_on_connect=False)
        print(f"READY {server.server_port}", flush=True)
        server.serve_forever()


if __name__ == "__main__":
    try:
        main()
    except ModuleNotFoundError as error:
        if error.name == "cryptography":
            print("ERROR " + os.environ.get("NFM_HTTPS_CRYPTO_ERROR", "Missing cryptography package"), flush=True)
        else:
            print(f"ERROR {error}", flush=True)
        sys.exit(1)
    except (OSError, ValueError) as error:
        print(f"ERROR {error}", flush=True)
        sys.exit(1)
