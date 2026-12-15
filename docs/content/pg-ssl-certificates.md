---
description: Certificate authentication for PostgreSQL connections
icon: simple/postgresql
tags:
  - postgresql
  - ssl
  - configuration
---

# PostgreSQL SSL Certificates

Martin supports SSL certificate authentication for PostgreSQL connections.
This guide covers certificate generation, PostgreSQL configuration, and Martin setup.

## When to Use SSL Certificates

Use SSL certificates for:

- Deployments where Martin and PostGIS are on separate machines
- Compliance requirements (PCI DSS, HIPAA, etc.)
- Cloud PostgreSQL deployments
- High-security environments requiring certificate-based authentication

## SSL Modes

--8<-- "images/pg/sslmode.svg"

There are not many cases where anything between the two recommended modes makes sense.
In particular, the default mode (`prefer`) does not make much sense.
From the postgres documentation:

> As is shown in the table, this makes no sense from a security point of view, and it only promises performance overhead if possible.
> It is only provided as the default for backward compatibility, and is not recommended in secure deployments.

For a fuller explanation of the different tradeoffs, refer to the [PostgreSQL SSL Certificates documentation](https://www.postgresql.org/docs/current/libpq-ssl.html#LIBPQ-SSL-CONFIG).

## Generating Certificates

For basic SSL encryption, you need:

- `server-cert.pem` - PostgreSQL server certificate
- `server-key.pem` - PostgreSQL server private key
- `ca-cert.pem` - Certificate Authority certificate

```raw
┌─────────────────┐    SSL/TLS     ┌─────────────────┐
│     Martin      │◄─────────────►│   PostgreSQL    │
└─────────────────┘   verify-full  └─────────────────┘
         │                                   │
    ┌─────────┐                        ┌─────────────┐
    │ CA Cert │                        │ Server Cert │
    │         │                        │ Server Key  │
    └─────────┘                        └─────────────┘
```

### Self-Signed Certificates

To generate certificates as a CA, you will need a private key.
To verify the certificate, you will need the CA certificate.

```bash
# Generate CA private key
openssl genrsa -out ca-key.pem 3072

# Generate CA certificate
openssl req -new -x509 -days 365 -key ca-key.pem -out ca-cert.pem \
    -subj "/C=US/ST=State/L=City/O=Organization/CN=Test CA"
```

You can then generate a server certificate:

```bash
# Generate server private key
openssl genrsa -out server-key.pem 3072

# Generate server certificate signing request with SAN extension
openssl req -new -key server-key.pem -out server-csr.pem \
    -subj "/C=US/ST=State/L=City/O=Organization/CN=localhost" \
    -addext "subjectAltName = DNS:localhost"

# Generate server certificate signed by CA with SAN extension
openssl x509 -req -days 365 -in server-csr.pem \
    -CA ca-cert.pem -CAkey ca-key.pem \
    -CAcreateserial -out server-cert.pem -extensions v3_req \
    -extfile <(printf "[v3_req]\nsubjectAltName = DNS:localhost")

# Set permissions
chmod 400 *-key.pem
chmod 444 *-cert.pem ca-cert.pem
```

### Production Certificates

For production, use certificates from:

- Regular Certificate Authorities (Let's Encrypt, DigiCert, GlobalSign)
- Cloud provider managed Certificate Authorities
- Organization-Internal Certificate Authority

## PostgreSQL Configuration

```yaml
services:
  db:
    image: postgis/postgis:17-3.5
    environment:
      POSTGRES_USER: postgres
      POSTGRES_PASSWORD: password
    ports:
      - "5432:5432"
    volumes:
      - ./server-cert.pem:/var/lib/postgresql/server.crt:ro
      - ./server-key.pem:/var/lib/postgresql/server.key:ro
    command:
      - -c
      - ssl=on
      - -c
      - ssl_cert_file=/var/lib/postgresql/server.crt
      - -c
      - ssl_key_file=/var/lib/postgresql/server.key
```

```bash
docker compose up
```

!!! tip
    Postgres requires specific file permissions and ownership for SSL certificates.
    In docker this can be a bit tricky:

    alpine images have `70:70` as the default `user:group`
    debian images have `999:999` as the default `user:group`

    You can change this by running the following commands:

    ```bash
    chown 999:999 *.pem
    chmod 400 *.pem
    ```

## Testing with psql

Test SSL Connection via

```bash
export PGSSLROOTCERT=ca-cert.pem
psql "postgres://postgres:password@localhost:5432/postgres?sslmode=verify-full"
```

!!! tip
    If you get file permission errors, make sure the current user can access the files.
    The previous step may set them to not readable by the current user.

Then, verify SSL Status by

```sql
-- Enable SSL info extension (required for ssl_is_used function)
CREATE EXTENSION IF NOT EXISTS sslinfo;

-- Check SSL status
SELECT ssl_is_used();

-- SSL connection details
SELECT * FROM pg_stat_ssl WHERE pid = pg_backend_pid();
```

## Martin Configuration

Martin can be configured using [the CLI](run-with-cli.md) or the [configuration file](config-file/index.md).
Which of them you choose is up to you.
You do not need to configure things twice.

??? "Configuration File (click to expand)"
    ```yaml
    postgres:
      ssl_root_cert: './ca-cert.pem'
      connection_string: 'postgres://postgres:password@localhost:5432/postgres?sslmode=verify-full'
    ```

??? "Command Line (click to expand)"
    ```bash
    martin --ca-root-file ./ca-cert.pem \
          "postgres://postgres:password@localhost:5432/postgres?sslmode=verify-full"
    ```

### Passwordless client certificate authentication

When PostgreSQL uses [certificate authentication](https://www.postgresql.org/docs/current/auth-cert.html),
omit the password, keep SSL enabled (`sslmode=verify-full` or `sslmode=verify-ca`; client certificates are ignored when `sslmode=disable`), and provide both client files.
The certificate's common name must match the database role or map to it through PostgreSQL's user name mapping.

??? "Configuration File (click to expand)"
    ```yaml
    postgres:
      connection_string: 'postgres://martin@postgres.default.svc.cluster.local:5432/maps?sslmode=verify-full'
      ssl_root_cert: /etc/postgres/ca.crt
      ssl_cert: /etc/postgres/client.crt
      ssl_key: /etc/postgres/client.key
    ```

??? "Command Line (click to expand)"
    ```bash
    martin --ca-root-file /etc/postgres/ca.crt \
           --ssl-cert /etc/postgres/client.crt \
           --ssl-key /etc/postgres/client.key \
           'postgres://martin@postgres.default.svc.cluster.local:5432/maps?sslmode=verify-full'
    ```

Use a PEM certificate chain with the client certificate first and an unencrypted
PEM private key in PKCS#1, PKCS#8, or SEC1 format. For a Kubernetes
[`podCertificate` projection](https://kubernetes.io/docs/concepts/storage/projected-volumes/#podcertificate-projected-volumes),
set both `ssl_cert` and `ssl_key` to the mounted `credentialBundlePath` file.
Martin opens the bundle once so both credentials come from the same rotation.

Martin validates the pair at startup and reads it again whenever PostgreSQL requests
a client certificate. If the files are unreadable or mismatched on reload, Martin logs a warning
and keeps using the last valid certificate until the files are valid again (once that
certificate expires, new connections fail until valid files are in place).
Existing pooled connections stay open. Restart Martin to reload `ssl_root_cert`.

## Troubleshooting

You can get more context via the following commands:

```bash
export PGSSLMODE=verify-full
export PGSSLROOTCERT=./ca-cert.pem
# Verbose psql
psql -h localhost -U postgres -d postgres -v

# Debug Martin
RUST_LOG=debug RUST_LOG_FORMAT=pretty martin --ca-root-file ./ca-cert.pem postgres://...
```

These are the errors that can occur:

??? "Certificate verification failed (click to expand)"
    - Check server certificate is signed by the CA
    - Verify the CA certificate path given as `--ca-root-file` or `ssl_root_cert`
    - Ensure certificate files are readable

??? "Hostname verification failed (click to expand)"
    - Server certificate CN/SAN must match hostname
    - Use `verify-ca` instead of `verify-full` if hostname doesn't match

??? "Permission denied (click to expand)"
    - Check certificate file permissions
    - Private keys should be `chmod 400` and readable by the user running the application

??? "Connection refused (click to expand)"
    - Verify PostgreSQL accepts SSL connections
    - Check `pg_hba.conf` allows SSL from your IP

## Security Best Practices if using postgres via SSL

- Use at least 3072-bit RSA keys
- Protect private keys with restricted permissions (`chmod 400`)
- Rotate certificates before expiration
- Use `verify-full` in production
- Monitor certificate expiration
- Store `ca-key.pem` securely (only needed for certificate management)
- Use secure secret management for production certificates
