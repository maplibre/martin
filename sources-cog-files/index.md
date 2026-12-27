# Cloud Optimized GeoTIFF File Sources

Martin supports serving raster sources such as local and remote [COG (Cloud Optimized GeoTIFF)](<https://cogeo.org/>) files.

## How Martin serves a COG

A COG stores one image per zoom level: the full-resolution image and its downsampled overviews. Each image is cut into internal tiles, so a `z/x/y` request maps onto exactly one of them.

Martin reads this mapping from the header once. Each tile is then one range read.

## File requirements

Because every served tile is exactly one internal tile of the file, nothing is resampled, and the file has to be laid out for that:

- The projected CRS must be [`EPSG:3857`](<https://epsg.io/3857>), with square pixels and no rotation.
- The full-resolution image and every overview must have the resolution of a `WebMercatorQuad` zoom level for their tile size, and their internal tiles must line up with that zoom's tiles. An image that does not, such as an overview starting part-way into a tile, is skipped with a warning rather than served shifted; the file is rejected only if none of its images can be served.
- The image must be stored in square tiles of one size, or in uncompressed strips, with interleaved bands (`PlanarConfiguration=1`) and `Orientation=1`. Striped images are split into 256 px tiles.
- Overviews are reduced-resolution images (`NewSubfileType=1`), or pages (`NewSubfileType=2`) half the size of the previous page. Other pages are skipped with a warning.

GDAL produces such files with `-co TILING_SCHEME=GoogleMapsCompatible -co ALIGNED_LEVELS=5`, see [COG generation with GDAL](<#cog-generation-with-gdal>).

## Supported formats

| compression | bands | served as |
| --- | --- | --- |
| JPEG | 8-bit gray, YCbCr, or RGB | JPEG, passed through |
| JPEG, with a mask | 8-bit gray, YCbCr, or RGB | WebP |
| JPEG | 8-bit RGBA | PNG |
| WebP | 8-bit RGB or RGBA | WebP, passed through |
| None, LZW, Deflate, ZSTD | 8-bit gray, gray + alpha, RGB, or RGBA | PNG |
| None, in strips | 8-bit gray, gray + alpha, RGB, or RGBA | PNG |

The files of a mosaic are passed through even with a mask. Tiles the file does not store (sparse files) and tiles outside the image are served as empty responses. Pixels equal to the file's `nodata` value in every band, or hidden by its transparency mask, are transparent, except in JPEG and WebP tiles that are passed through; set [`format`](<#tile-format>) to `png` or `webp` to hide them there too.

Not supported yet:

- elevation data and other images that are not 8-bit (16-bit or floating point)
- transparency masks of images stored in strips, and of the files behind a STAC API or tile index, which are ignored

## Run Martin with CLI to serve cog files

```bash
# Configured with a directory containing `*.tif` or `*.tiff` TIFF files.
martin /with/tiff/dir1 /with/tiff/dir2
# Configured with dedicated TIFF files, local or remote.
martin /path/to/target1.tif https://example.org/path/cog.tif
# Configured with a combination of directories and dedicated TIFF files.
martin /with/tiff/files /path/to/target1.tif /path/to/target2.tiff
# Configured with a remote prefix; every TIFF object under it becomes a source.
martin s3://bucket/imagery/
```

## Run Martin with configuration file

To add a COG in martin, simply add

```yml
# Cloud Optimized GeoTIFF File Sources
cog:
  # Interval between remote polls (HEAD checks and prefix re-listings). Defaults to "10m".
  # Set to "0s" to disable remote polling and remote-prefix discovery.
  reload_interval: 10m
  # Authentication, endpoint, and HTTP client settings are documented under "Remote COG" below.
  allow_http: true
  paths:
    # scan this whole dir, matching all *.tif and *.tiff files
    - /dir-path
    # specific TIFF file will be published as a cog source
    - /path/to/cog_file1.tif
    - /path/to/cog_file2.tiff
    # every TIFF object under this remote prefix becomes a cog source
    - s3://my-bucket/imagery/
  sources:
    # named source matching source name to a single file, local or remote
     cog-src1: /path/to/cog1.tif
     cog-src2: https://example.org/path/cog2.tif
  # mosaics of many files, see "Mosaic of many COGs" below
  mosaics:
    ortho:
      path: s3://my-bucket/ortho/{quadkey}.tif
      zoom: 16
```

> [!TIP]
>
> **Scanning subdirectories**
>
> Set `recursive: true` next to `paths` to scan subdirectories too. A nested file is named by its path relative to the scanned directory with `/` replaced by `.`, so `2024/roads.tif` becomes `2024.roads`.

> [!TIP]
>
> **Per-project directories**
>
> List a directory of project directories under `collections` to publish every file inside a project as `<project>.<file>`, so `/projects/tiles/project1/elevation.tif` becomes `project1.elevation`.

## Mosaic of many COGs

Large imagery is often cut into many COGs, one per tile at some zoom level, and named after that tile. A mosaic source serves all of them as one source, without listing or indexing the files: a request for `z/x/y` is routed to the file of its ancestor tile at the mosaic's `zoom`.

```yaml
cog:
  mosaics:
    ortho:
      # Where the files are, local or remote, naming each file by its tile at `zoom`:
      # {quadkey}, or {x} and {y} with an optional {z}, e.g. /data/ortho/{z}/{x}/{y}.tif.
      # Use {-y} for rows counted from the bottom (TMS), e.g. /data/quads/{x}-{-y}.tif.
      path: s3://my-bucket/ortho/{quadkey}.tif
      # The zoom level at which each file covers exactly one tile. It is also the lowest zoom served.
      zoom: 16
      # The highest zoom served. Defaults to the highest zoom of the file opened at startup.
      maxzoom: 20
      # How many opened files (and known-missing ones) are kept at once. Defaults to 1000.
      max_cached_files: 1000
      # How long an opened file is kept before it is opened again. Defaults to "10m".
      file_expiry: 10m
      # How long an opened file is kept without being used. Defaults to none: kept until `file_expiry`.
      file_idle_timeout: 5m
      # Like a source, a mosaic also takes `cache`, `cache_control`, `convert_to_hillshade`, and `convert_to_contour`.
```

- Every file must meet the [file requirements](<#file-requirements>), cover its tile at `zoom`, and use the same tile size and format as the others. A file that does not is reported as an error for the tiles it would serve.
- Files without GeoTIFF tags must be square, and are placed on the tile in their file name.
- At startup, Martin lists the location until it finds one file whose name matches the template, and opens it to learn the tile size and format. For a remote mosaic this needs permission to list the bucket prefix.
- Other files are opened on first use with a `HEAD` request and one header read (one per IFD if IFDs come after the pixel data), and kept for `file_expiry`. Tiles whose file does not exist, below `zoom`, or beyond the files' own zoom range are served as empty responses.
- Mosaics are not watched or polled: replaced and added files are picked up once their cache entry expires.

## Imagery from a STAC API

Imagery catalogs such as [Earth Search](<https://earth-search.aws.element84.com/v1>) publish each scene as a STAC item, in its own UTM zone and on its own pixel grid, overlapping its neighbors and earlier scenes of the same place. `cog.stac` serves such a collection as one source: for each tile, Martin searches the STAC API for the items over it and paints them onto the tile, reprojected to Web Mercator.

```yaml
cog:
  # Settings for reading the assets, shared with every other COG source.
  # The NAIP bucket is requester-pays, so requests must say who pays.
  aws_request_payer: true
  aws_region: us-west-2
  stac:
    naip:
      # The root of the STAC API. Items are searched at its `/search` endpoint.
      url: https://earth-search.aws.element84.com/v1
      # The collection to search.
      collection: naip
      # The key of the asset read from each item.
      asset: image
      # The bands to serve, by number (counted from 1) or by `eo:bands` name: one for gray, three for RGB.
      # When unset, [red, green, blue], or the first three bands if the asset does not name its bands.
      bands: [red, green, blue]
      # A STAC `datetime` the items must fall in. When unset, any time.
      datetime: 2018-01-01T00:00:00Z/..
      # A STAC query extension filter, sent as is. When unset, none.
      query:
        naip:state:
          eq: ca
      # Which items cover a pixel first: `newest` or `oldest`. When unset, `newest`.
      order: newest
      # The lowest zoom served. Lower zooms are empty.
      minzoom: 12
      # The highest zoom served. When unset, the zoom at which the first item found is fully detailed.
      maxzoom: 19
      # Each search covers one tile at this zoom, and serves every tile below it. When unset, `minzoom`.
      search_zoom: 12
      # How long a search result is kept before searching again. When unset, "1d".
      search_expiry: 1d
      # How many search results are kept at once. When unset, 10000.
      max_cached_searches: 10000
      # How many items one search reads, counting those without the asset; the rest are not painted and a warning is logged. When unset, 1000.
      max_items_per_search: 1000
      # The sample value of pixels without data, overriding each file's own nodata value. When unset, the file's.
      nodata: 0
      # How many opened files are kept at once, and for how long. Same as for a mosaic.
      max_cached_files: 1000
      file_expiry: 10m
      file_idle_timeout: 5m
      # Rendered tiles are only kept in the tile cache when `cache` is set, as it does not expire with `search_expiry`;
      # pair it with the top-level `cache.expiry`. Like a source, a STAC source also takes `cache_control`.
      cache:
        minzoom: 12
```

- At startup, Martin reads the collection for its extent and band names, and opens the first item that matches the filters to check that it can be served. A source that cannot is reported like any other invalid source.
- One search covers one tile at `search_zoom`, and is kept for `search_expiry`: every tile below it is served from that one search. Each search follows the API's `next` links until it has read `max_items_per_search` items, sorted by `datetime` (and `id`, so pages do not skip items of the same `datetime`).
- A tile is painted from the items over it in `order`. A pixel takes the first item that has data for it, so later items only fill what earlier ones leave empty (outside their extent, or `nodata` in all served bands); painting stops once every pixel is set. With `order: newest`, every pixel shows its most recent scene.
- Tiles are 256 px PNGs, transparent where no item has data, unless [`format`](<#tile-format>) says otherwise. Tiles no item covers are served as empty responses.
- Files are reprojected with nearest-neighbor resampling, from the coarsest overview that is still at least as detailed as the tile. A tile more than 4 times coarser than that overview is refused, so files need overviews down to `minzoom`. A pixel whose alpha band is 0 counts as empty, like `nodata`. They must be tiled COGs with 8-bit samples stored pixel-interleaved, in Web Mercator or a UTM zone (EPSG:326xx, 327xx, 269xx, or 258xx). `NAD83` and `ETRS89` coordinates are read as `WGS84` ones, without a datum shift.
- Asset `href`s are read with the `cog` object-store settings, so `s3://`, `gs://`, `az://` and `https://` assets all work.

## Imagery listed by a tile index

A tile index is a GeoPackage with one row per COG: the file's footprint and its location. `cog.tile_index` serves the files it lists as one source, reprojected to Web Mercator. GDAL's `gdaltindex` writes one from any set of files, local or remote:

```bash
# Header reads only: one small range request per file.
export AWS_REQUEST_PAYER=requester
aws s3 ls --recursive --request-payer requester s3://naip-visualization/ca/2020/60cm/rgb/ \
  | awk '/\.tif$/ {print "/vsis3/naip-visualization/" $4}' > files.txt
gdaltindex -f GPKG -t_srs EPSG:4326 -src_srs_name src_srs naip_ca_2020.gpkg --optfile files.txt
```

```yaml
cog:
  # Settings for reading the files, shared with every other COG source.
  aws_request_payer: true
  aws_region: us-west-2
  tile_index:
    naip:
      # The GeoPackage tile index.
      path: /data/naip_ca_2020.gpkg
      # The feature table to read. When unset, the only feature table in the file.
      layer: naip_ca_2020
      # The column holding each file's location. When unset, `location`, as `gdaltindex` writes it.
      location_field: location
      # The bands to serve, by number (counted from 1): one for gray, three for RGB. When unset, [1, 2, 3].
      bands: [1, 2, 3]
      # The lowest zoom served. Lower zooms are empty.
      minzoom: 16
      # The highest zoom served. When unset, the zoom at which the first file is fully detailed.
      maxzoom: 19
      # The sample value of pixels without data, overriding each file's own nodata value. When unset, the file's.
      nodata: 0
      # How many opened files are kept at once, and for how long. Same as for a mosaic.
      max_cached_files: 1000
      file_expiry: 10m
      file_idle_timeout: 5m
```

- At startup, Martin reads the whole index into memory and opens its first file to check that it can be served. A source that cannot is reported like any other invalid source.
- The footprints must be in `EPSG:4326`, as `gdaltindex -t_srs EPSG:4326` writes them; each file may be in its own projection.
- Locations may be URLs (`s3://`, `gs://`, `az://`, `https://`), GDAL `/vsis3/`, `/vsigs/`, `/vsiaz/` or `/vsicurl/` paths, or local paths, relative to the index file unless absolute. They are read with the `cog` object-store settings.
- A tile is painted from the files whose footprints touch it, in the index's row order: a pixel takes the first file that has data for it, so later files only fill what earlier ones leave empty. To have the newest imagery win, list it first.
- Tiles are 256 px PNGs, transparent where no file has data, unless [`format`](<#tile-format>) says otherwise. They are resampled, reprojected and checked like those of a [STAC source](<#imagery-from-a-stac-api>).

The guide [Serving NAIP imagery from S3 with a tile index](<https://maplibre.org/martin/recipe-cog-naip/index.md>) walks through this end to end, with a map page.

## Tile format

Every COG source can re-encode its tiles instead, with `format`, `quality` and `background`. Set them on a mosaic, STAC or tile index source, or at the top of `cog` for the files under `paths` and `sources`.

```yaml
cog:
  # The COG files under `paths` and `sources`
  format: webp
  quality: lossless
  tile_index:
    naip:
      path: /data/naip_ca_2020.gpkg
      minzoom: 16
      # `png`, `webp` or `jpeg`. When unset, JPEG and WebP tiles are passed through and others are PNG.
      format: webp
      # 1 (smallest) to 100 (best), or `lossless` for `webp`. When unset, 80.
      quality: 80
    naip_jpeg:
      path: /data/naip_ca_2020.gpkg
      minzoom: 16
      format: jpeg
      # The CSS color shown where tiles are transparent, as JPEG has no alpha. When unset, white.
      background: black
```

| `format` | transparency | 256 px NAIP tile vs PNG |
| --- | --- | --- |
| `png` | kept | 1x |
| `webp` | kept exactly, even lossy | \~8x smaller at 80 |
| `jpeg` | painted over `background` | \~5x smaller at 80 |

- A set `format` decodes every tile and encodes it again, also JPEG and WebP tiles that would be passed through, so each re-encode of lossy tiles loses detail again.
- A lossy WebP takes about 4 ms per 256 px tile and a JPEG about 1 ms; both run on a blocking thread, not the request worker.
- `format` cannot be combined with `convert_to_hillshade` or `convert_to_contour`, which encode their own tiles.

## COG Hot Reload

Martin picks up changed COGs without a restart, except for local files listed one by one. How quickly depends on where the COG is:

### Local directories

Directories in `cog.paths` are watched with filesystem events:

- **File added** - the new source appears in the catalog.
- **File modified** - the source is reloaded and its tile cache is invalidated.
- **File removed** - the source is removed from the catalog.

Local files listed directly in `cog.paths` or `cog.sources` are loaded at startup and not watched.

### Remote files and prefixes

Object stores and HTTP(S) servers send no events, so Martin polls them every `cog.reload_interval` (default `10m`):

- **Remote files** - URLs in `cog.paths`, `cog.sources`, or on the CLI are loaded at startup. At each poll a `HEAD` request checks them, and a source is rebuilt when its `ETag` or `Last-Modified` changes.
- **Remote prefixes** - prefixes in `cog.paths` are first listed when polling starts, and listed again at each poll. Each listing is compared with the last one, so added, replaced, and removed TIFF objects are added, rebuilt, and removed.

Setting `reload_interval` to `0s` turns polling off: remote files still load at startup but are not checked again, and remote prefixes are never listed, so their sources never load.

If a `HEAD` request or prefix listing fails, Martin keeps serving what it had, so a short outage does not remove live sources. A prefix that has not been listed successfully yet is retried at the next poll. With `on_invalid: warn`, a file that fails to load is also retried at the next poll; a replacement that fails to load leaves the previous version in place.

### Mosaics

Mosaics are not watched or polled. Each file is kept open for `file_expiry` and opened again on its next use, which picks up replaced and added files. A file unused for `file_idle_timeout` is closed early and also opened again on its next use.

## Remote COG

Remote COGs are read with byte-range requests, so Martin fetches the TIFF metadata and image chunks it needs instead of downloading the complete object first. Only `.tif` and `.tiff` objects under a listed prefix are published, using the file stem as the initial source ID. An object that is also configured under `cog.sources` is skipped by the listing, so it is served once, under its configured ID and with its own settings.

```yaml
cog:
  reload_interval: 1m
  endpoint: http://localhost:9000
  region: us-east-1
  allow_http: true
  access_key_id: ${AWS_ACCESS_KEY_ID}
  secret_access_key: ${AWS_SECRET_ACCESS_KEY}
  paths:
    - s3://my-bucket/imagery/
  sources:
    mosaic: s3://my-bucket/imagery/mosaic.tif
    raster: https://tiles.example.org/mosaic.tif
```

Remote files are read with byte-range requests, so Martin fetches only the metadata and tile or image chunks it needs instead of downloading the complete object first. The same option names and credential-resolution rules apply to PMTiles and COG sources. Place these options directly under the source kind's `pmtiles` or `cog` configuration section.

### HTTP(S)

An HTTP(S) URL can identify an individual file. The supported schemes are `https://` and `http://`. Plain `http://` URLs are refused unless `allow_http` is set to `true`. This option can only be set in the configuration file, so a plain `http://` URL cannot be passed on the command line. Prefer HTTPS outside trusted networks.

HTTP(S) URLs cannot be used for prefix discovery because Martin cannot enumerate an ordinary web directory. Cloud-provider HTTPS endpoints are handled as ordinary HTTP URLs. Use a provider-specific scheme below when Martin must apply cloud credentials or list a prefix.

### Amazon S3 and S3-compatible storage

The S3 backend also works with API-compatible providers such as [MinIO](<https://www.min.io/>), [Ceph](<https://docs.ceph.com/en/latest/radosgw/s3/>), [Cloudflare R2](<https://developers.cloudflare.com/r2/>), and [Hetzner Object Storage](<https://www.hetzner.com/storage/object-storage/>).

Use these provider-specific schemes for authenticated access and prefix listing:

- `s3://<bucket>/<path>`
- `s3a://<bucket>/<path>`

Public or presigned individual objects can also use standard HTTPS endpoint forms:

- `https://s3.<region>.amazonaws.com/<bucket>/<path>`
- `https://<bucket>.s3.<region>.amazonaws.com/<path>`
- `https://<account-id>.r2.cloudflarestorage.com/<bucket>/<path>`

A directly configured object requires `s3:GetObject`. Discovering a prefix additionally requires `s3:ListBucket` on the bucket, scoped to that prefix where appropriate.

> [!TIP]
>
> **Provider-specific option names**
>
> Every S3 setting is also available with an `aws_` prefix, such as `aws_endpoint` and `aws_region`. Prefixes are useful when one source kind contains settings for multiple cloud providers.

#### Available Amazon S3 settings

> [!TIP]
>
> Next to the explicit configuration for auth and endpoints below, you can also use `profile` (for example `profile: staging`) to specify an [AWS SDK profile](<https://docs.aws.amazon.com/sdkref/latest/guide/file-format.html>). Explicit configuration overrides profiles.

> [!TIP]
>
> **Task roles on ECS, Fargate and EKS**
>
> Martin picks up the credential-discovery variables these runtimes inject (`AWS_CONTAINER_CREDENTIALS_RELATIVE_URI`, `AWS_CONTAINER_CREDENTIALS_FULL_URI`, `AWS_CONTAINER_AUTHORIZATION_TOKEN_FILE`, `AWS_WEB_IDENTITY_TOKEN_FILE`, `AWS_ROLE_ARN`, `AWS_ROLE_SESSION_NAME`, `AWS_ENDPOINT_URL_STS`) automatically, so task roles, IRSA and Pod Identity work without any of the settings below. Explicit configuration and `profile` override them. On EC2, the instance metadata service is used when nothing else is configured.

#### AWS specific Authentication & Credentials

| configuration | description | example |
| --- | --- | --- |
| `access_key_id` | AWS Access Key | `AKIAIOSFODNN7EXAMPLE` |
| `secret_access_key` | Secret Access Key | `wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY` |
| `session_token`<br>`token` | AWS session token used for temporary credentials | `IQoJb3JpZ2luX2VjEOr...` |
| `web_identity_token_file` | Web identity token file path for AssumeRoleWithWebIdentity | `/var/run/secrets/eks.amazonaws.com/serviceaccount/token` |
| `role_arn` | Role ARN to assume with web identity token | `arn:aws:iam::123456789012:role/MyWebIdentityRole` |
| `role_session_name` | Session name for web identity assumption | `my-session` |
| `endpoint_url_sts` | Custom STS endpoint for web identity token exchange | `https://sts.amazonaws.com` |

#### AWS specific Connection & Endpoint Configuration

| configuration | description | example |
| --- | --- | --- |
| `region` | AWS region<br>Defaults to `us-east-1` | `us-west-2` |
| `bucket`<br>`bucket_name` | Bucket name | `my-app-bucket` |
| `endpoint`<br>`endpoint_url` | Custom S3 endpoint<br>Defaults to regional endpoint<br>Ensure consistency with `virtual_hosted_style_request`<br>By default, **only HTTPS schemes are enabled**; enabling HTTP can expose sensitive data<br>Local testing example: `"http://localhost:4566"` | `https://s3.us-west-2.amazonaws.com` |
| `metadata_endpoint` | Instance metadata endpoint (IPv4 default `http://169.254.169.254`)<br>IPv6 alternative: `http://fd00:ec2::254` | `http://169.254.169.254` |
| `container_credentials_relative_uri` | ECS container credentials relative URI | `/v2/credentials/12345678-1234-1234-1234-123456789012` |
| `container_credentials_full_uri` | EKS container credentials full URI | `http://169.254.170.2/v2/credentials/abc123` |
| `container_authorization_token_file` | Authorization token file for EKS container creds | `/var/run/secrets/eks.amazonaws.com/serviceaccount/token` |

#### AWS specific Request Behavior & Fallbacks

| configuration | description | example |
| --- | --- | --- |
| `imdsv1_fallback` | Fall back to IMDSv1 if IMDSv2 is **not supported** (useful for older kube2iam deployments)<br>**Security note:** AWS recommends IMDSv2 only; IMDSv1 is vulnerable to [SSRF attacks](<https://aws.amazon.com/blogs/security/defense-in-depth-open-firewalls-reverse-proxies-ssrf-vulnerabilities-ec2-instance-metadata-service/>)<br>Has no effect if not using instance credentials | `true` |
| `virtual_hosted_style_request` | Use virtual-hosted-style requests instead of path-style<br>Endpoint must match the style<br>Ensures correct bucket addressing for security and routing | `true` |
| `skip_signature` | Skip signing request<br>**Security warning:** Unsigned requests may expose credentials or allow tampering if endpoint is public | `true` |
| `unsigned_payload` | Use unsigned payload option (`UNSIGNED-PAYLOAD`) instead of signed<br>**Impact:** Checksums for request body are not computed in canonical requests, which can reduce integrity guarantees<br>Default is signed payload with checksum | `true` |
| `disable_tagging` | Disable tagging objects (useful if unsupported by backend) | `true` |
| `s3_express` | Enable S3 Express One Zone | `true` |
| `request_payer` | Enable S3 Requester Pays | `true` |

#### AWS Specific Object Integrity & Encryption

| configuration | description | example |
| --- | --- | --- |
| `checksum_algorithm` | Checksum algorithm for uploads | `SHA256` |
| `server_side_encryption` | Type of server-side encryption:<br>`AES256` (SSE-S3)<br>`aws:kms` (SSE-KMS)<br>`aws:kms:dsse` (DSSE-KMS)<br>`sse-c` | `AES256` |
| `sse_kms_key_id` | KMS Key ID for SSE-KMS or DSSE-KMS | `arn:aws:kms:us-east-1:123456789012:key/abcd-1234-efgh-5678` |
| `sse_bucket_key_enabled` | Use bucket's default KMS key (`true`/`false`) | `true` |
| `sse_customer_key_base64` | Base64-encoded 256-bit key for SSE-C | `MDEyMzQ1Njc4OUFCQ0RFRjAxMjM0NTY3ODlBQkNERUY=` |

### Google Cloud Storage

Use a `gs://<bucket>/<path>` URL for Google Cloud Storage.

> [!TIP]
>
> **Provider-specific option names**
>
> Every Google Cloud Storage setting is also available with a `google_` prefix.

#### Available Google Cloud Storage settings

#### Google specific configuration

| configuration | description | example |
| --- | --- | --- |
| `base_url` | Sets the base URL for communicating with GCS.<br>If not explicitly set, it will be:<br>1\. Derived from the service account credentials, if provided<br>2\. Otherwise, uses the default GCS endpoint | `https://storage.googleapis.com` |
| `service_account`<br>`service_account_path` | Path to the service account file | `some/path/to/file` |
| `service_account_key` | The serialized service account key | `{"private_key": "private_key", "private_key_id": "private_key_id", "client_email":"client_email", "disable_oauth":true}` |
| `bucket`<br>`bucket_name` | Bucket name | `foobar-abc` |
| `application_credentials` | Set the path to the [application credentials file](<https://cloud.google.com/docs/authentication/provide-credentials-adc>) | `some/path/to/file` |
| `skip_signature` | Skip signing request | `true` |

### Microsoft Azure Storage

Use these provider-specific schemes for authenticated access and prefix listing:

- `abfs://<container>/<path>` and `abfss://<container>/<path>`
- `abfs://<file-system>@<account-name>.dfs.core.windows.net/<path>` and its `abfss://` form
- `az://<container>/<path>`
- `adl://<container>/<path>`
- `azure://<container>/<path>`

Public or presigned individual objects can also use Azure HTTPS endpoints:

- `https://<account>.dfs.core.windows.net/<container>/<path>`
- `https://<account>.blob.core.windows.net/<container>/<path>`
- the equivalent Microsoft Fabric DFS and Blob endpoints

> [!TIP]
>
> **Provider-specific option names**
>
> Every Azure setting is also available with an `azure_` prefix.

#### Available Microsoft Azure settings

#### Azure specific Authentication & Credentials

| configuration | description | example |
| --- | --- | --- |
| `account_name` | Name of the Azure Storage account | `myaccount` |
| `access_key`<br>`account_key`<br>`master_key` | Master key for accessing the storage account<br><br>**Security note:**<br>Keep this key secret; anyone with access can read/write all data in the account | `abcd1234efgh5678ijkl9012mnop3456qrst7890uvwx1234yzab5678cdef9012` |
| `client_id` | Service principal client ID for OAuth authorization | `12345678-90ab-cdef-1234-567890abcdef` |
| `client_secret` | Service principal client secret for OAuth authorization<br>**Security note:** Must be kept confidential | `s3cr3tV@lu3!` |
| `tenant_id`<br>`authority_id` | Tenant ID used in OAuth flows | `abcdef12-3456-7890-abcd-ef1234567890` |
| `authority_host` | Authority host used in OAuth flows | `https://login.microsoftonline.com/` |
| `sas_key`<br>`sas_token` | Shared Access Signature (percent-encoded)<br><br>**Security note:**<br>Grants scoped access; treat as sensitive credentials | `sv=2021-06-08&ss=b&srt=sco&sp=rwdl`<br>`&se=2025-12-31T23:59:00Z&sig=ABCDEF1234567890` |
| `bearer_token`<br>`token` | Bearer token for requests<br><br>**Security note:**<br>Token must be protected; use HTTPS | `eyJ0eXAiOiJKV1QiLCJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9...` |
| `identity_endpoint`<br>`msi_endpoint` | Endpoint to request a managed identity token | `http://169.254.169.254/metadata/identity/oauth2/token` |
| `object_id` | Object ID for use with managed identity authentication | `12345678-90ab-cdef-1234-567890abcdef` |
| `msi_resource_id` | Resource ID for managed identity authentication | `/subscriptions/12345678-90ab-cdef-1234-567890abcdef/`<br>`resourcegroups/myrg/providers/Microsoft.ManagedIdentity/`<br>`userAssignedIdentities/myidentity` |
| `federated_token_file` | File containing token for Azure AD workload identity federation | `/var/run/secrets/azure/federated-token` |
| `use_azure_cli` | Use Azure CLI for acquiring access token | `true` |

#### Azure specific Connection & Endpoint Configuration

| configuration | description | example |
| --- | --- | --- |
| `endpoint` | Override endpoint used to communicate with blob storage | `https://myaccount.blob.core.windows.net` |
| `object_store_use_emulator`<br>`use_emulator` | Use Azurite storage emulator | `true` |
| `use_fabric_endpoint` | Use Azure Fabric endpoint (account.dfs.fabric.microsoft.com) | `true` |
| `container_name` | Container name in the storage account | `mycontainer` |

#### Azure specific Request Behavior & Security Options

| configuration | description | example |
| --- | --- | --- |
| `skip_signature` | Skip signing requests<br><br>**Security warning:**<br>Unsigned requests may expose sensitive data or allow tampering; use only in secure or local environments | `true` |
| `disable_tagging` | Disable object tagging (useful if backend does not support it) | `true` |
| `fabric_token_service_url` | URL of Fabric token service | `https://fabric-token.mycompany.com` |
| `fabric_workload_host` | Host for Fabric workload | `https://workload.fabric.mycompany.com` |
| `fabric_session_token` | Session token for Fabric<br><br>**Security note:** Must be protected; use HTTPS | `eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9...` |
| `fabric_cluster_identifier` | Identifier for Fabric cluster | `fabric-cluster-01` |

### HTTP client settings

The following security, connection, and proxy settings apply to HTTP(S) and the cloud backends above.

#### Available client settings

#### Security options

| configuration | description | example |
| --- | --- | --- |
| `allow_http` | Allow non-TLS, i.e. non-HTTPS connections<br><br>**Security warning:**<br>If you enable this option, attackers may be able to read the data you request<br><br>Defaults to `false` | `true` |
| `allow_invalid_certificates` | Skip certificate validation on https connections<br><br>**Security warning:**<br>You should think very carefully before using this method. If invalid certificates are trusted, any certificate for any site will be trusted for use. This includes expired certificates. This introduces significant vulnerabilities, and should only be used as a last resort or for testing | `true` |

#### Connection options

| configuration | description | example |
| --- | --- | --- |
| `user_agent` | User-Agent header to be used by this client | `martin 1.0.0` |
| `randomize_addresses` | Randomize order addresses that the DNS resolution yields.<br>This will spread the connections across more servers. | `true` |
| `connect_timeout` | Timeout for only the connect phase of a Client | `5s` |
| `read_timeout` | Timeout for each read operation, reset after every successful read.<br>Useful for detecting stalled connections when the response size is unknown.<br>Disabled by default; timeout errors are retried | `30s` |
| `timeout` | The timeout is applied from when the request starts connecting until the response body has finished | `10s` |
| `pool_idle_timeout` | The pool max idle timeout | `5m` |
| `pool_max_idle_per_host` | maximum number of idle connections per host | `10` |
| `http1_only` | Only use http1 connections | `false` |
| `http2_only` | Only use http2 connections | `false` |
| `http2_keep_alive_interval` | Interval for HTTP2 Ping frames should be sent to keep a connection alive. | `15s` |
| `http2_keep_alive_timeout` | Timeout for receiving an acknowledgement of the keep-alive ping. | `15s` |
| `http2_keep_alive_while_idle` | Enable HTTP2 keep alive pings for idle connections | `true` |
| `http2_max_frame_size` | Sets the maximum frame size to use for HTTP2. |  |

#### Proxy settings

| configuration | description | example |
| --- | --- | --- |
| `proxy_url` | HTTP proxy to use for requests | `http://proxy.example.com:8080` |
| `proxy_ca_certificate` | PEM-formatted CA certificate for proxy connections | `-----BEGIN CERTIFICATE-----`<br>...<br>`-----END CERTIFICATE-----` |
| `proxy_excludes` | List of hosts that bypass proxy | `example.com`, `maplibre.org` |

### URLs, secrets, and saved configuration

Martin preserves URL query strings on object requests, so presigned and token-authenticated URLs work at runtime. When it derives object URLs from a listed prefix, it retains the configured scheme, URL user information, host, custom port, query, and fragment.

For safety, errors and logs remove URL user information, query strings, and fragments. `--save-config` also removes those URL components, cloud credentials, customer-provided encryption keys, and proxy user information. A saved configuration therefore cannot retain a presigned URL token or inline credential; provide the secret again before restarting from the generated file. Non-secret object-store settings retain their scalar types in saved configuration.

## About COG

[COG](<https://cogeo.org/>) is just Cloud Optimized GeoTIFF file.

TIFF is an image file format. TIFF tags are something like key-value pairs inside to describe the metadata about a TIFF file, ike `ImageWidth`, `ImageLength`, etc.

GeoTIFF is a valid TIFF file with a set of TIFF tags to describe the 'Cartographic' information associated with it.

COG is a valid GeoTIFF file with some requirements for efficient reading. That is, all COG files are valid GeoTIFF files, but not all GeoTIFF files are valid COG files. For quick access to tiles in TIFF files, Martin relies on the requirements/recommendations(like the [requirement about Reduced-Resolution Subfiles](<https://docs.ogc.org/is/21-026/21-026.html#_requirement_reduced_resolution_subfiles>) and [the content dividing strategy](<https://docs.ogc.org/is/21-026/21-026.html#_tiles>)) so we use the term `COG` over `GeoTIFF` in our documentation and configuration files.

You may want to visit these specs:

- [TIFF 6.0](<https://www.itu.int/itudoc/itu-t/com16/tiff-fx/docs/tiff6.pdf>)
- [GeoTIFF](<https://docs.ogc.org/is/19-008r4/19-008r4.html>)
- [Cloud Optimized GeoTIFF](<https://docs.ogc.org/is/21-026/21-026.html>)

### COG generation with GDAL

You could generate cog with `gdal_translate` or `gdalwarp`. See more details in [gdal doc](<https://gdal.org/en/latest/drivers/raster/cog.html>).

```bash
# gdal-bin installation
# sudo apt update
# sudo apt install gdal-bin

# gdalwarp, warping to Web Mercator
gdalwarp src1.tif src2.tif out.tif -of COG -co TILING_SCHEME=GoogleMapsCompatible -co ALIGNED_LEVELS=5

# or gdal_translate
gdal_translate input.tif output_cog.tif -of COG -co TILING_SCHEME=GoogleMapsCompatible -co ALIGNED_LEVELS=5
```
