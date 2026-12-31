"""Certificates for the tests, made with the openssl command in a directory of their own."""
import os, subprocess, tempfile

DIR = tempfile.mkdtemp()


def path(name):
    return os.path.join(DIR, name)


def write(name, text):
    with open(path(name), "w") as f:
        f.write(text)


def openssl(*args):
    subprocess.run(["openssl", *args], cwd=DIR, check=True, capture_output=True)


def curve(name):
    # LibreSSL writes out the whole curve unless told to name it.
    return ("ec", "-pkeyopt", f"ec_paramgen_curve:{name}", "-pkeyopt", "ec_param_enc:named_curve")


def authority(name, signer=None):
    """A certificate authority that signs itself, or an intermediate one that `signer` vouches for."""
    may = "keyUsage=critical,keyCertSign\nbasicConstraints=critical,CA:TRUE\nsubjectKeyIdentifier=hash\n"
    # A config of its own: with the system's, OpenSSL 1.1.1 puts some extensions in twice.
    write(f"{name}.conf", f"[req]\ndistinguished_name=d\nx509_extensions=x\n[d]\n[x]\n{may}")
    new = ("-config", f"{name}.conf", "-newkey", *curve("prime256v1"), "-nodes", "-keyout", f"{name}.key", "-subj", f"/CN={name}")
    if signer:
        openssl("req", *new, "-out", f"{name}.csr")
        sign(name, signer, may)
    else:
        openssl("req", "-x509", *new, "-out", f"{name}.pem", "-days", "30")


def sign(name, ca, extensions):
    write(f"{name}.ext", extensions)
    openssl("x509", "-req", "-sha256", "-in", f"{name}.csr", "-CA", f"{ca}.pem", "-CAkey", f"{ca}.key", "-CAcreateserial", "-out", f"{name}.pem", "-days", "30", "-extfile", f"{name}.ext")


def certificate(name, ca, names, key=curve("prime256v1"), dates=None):
    """A site's certificate for `names`, signed by `ca`; `dates` are its first and its last."""
    extensions = f"subjectAltName={names}\nextendedKeyUsage=serverAuth\nbasicConstraints=CA:FALSE\n"
    openssl("req", "-config", f"{ca}.conf", "-newkey", *key, "-nodes", "-keyout", f"{name}.key", "-out", f"{name}.csr", "-subj", "/CN=site")
    if not dates:
        return sign(name, ca, extensions)
    write(f"{name}.ext", extensions)
    write("signing.conf", "[ca]\ndefault_ca=c\n[c]\ndatabase=index\nnew_certs_dir=.\nserial=serial\ndefault_md=sha256\npolicy=p\n[p]\ncommonName=supplied\n")
    write("index", "")
    write("serial", "01\n")
    openssl("ca", "-batch", "-config", "signing.conf", "-in", f"{name}.csr", "-cert", f"{ca}.pem", "-keyfile", f"{ca}.key", "-out", f"{name}.pem", "-notext", "-startdate", dates[0], "-enddate", dates[1], "-extfile", f"{name}.ext")
