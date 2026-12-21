# Hoppscotch CLI <font size=2><sup>ALPHA</sup></font>

Run collections in CI or use the mouse to build and send HTTP requests in your terminal.

## Install with mise

Run these commands from outside the source tree. The release includes a matching Node.js runtime and native script sandbox for Linux (glibc) and macOS on x64 and arm64.

```sh
mise use -g github:KonghaYao/hoppscotch@0.31.6
mise exec -- hopp --version
mise exec -- hopp tui
```

In a shell with mise activated, use `hopp` and `hopp-tui` directly. For a single invocation without changing your configuration, run `mise x github:KonghaYao/hoppscotch@0.31.6 -- hopp test collection.json`. A source checkout still uses Node and pnpm for development.

### Interactive terminal

Open `hopp tui [url]` or `hopp-tui [url]` in a terminal with SGR mouse support. The URL is prefilled without sending anything. Use at least 56 columns and 16 rows. Wide terminals show the request and response side by side. In a stacked layout, drag the horizontal divider to resize the panels.

![Hoppscotch with session history, query parameters and a formatted response from a local example server](docs/terminal.png)

1. Click the method dropdown and the URL field, or click **Use example URL**. Double-click a field to select all its text. Drag to select a range. Edits take effect immediately.
2. Click **Params** or **Headers** to edit a table. Toggle a row to include or exclude it. The enabled query parameters and the URL update together. **Body** accepts multiline input. **Use JSON** sets the request Content-Type. For GraphQL, select POST and enter the query as JSON.
3. Click **Send** or **Cancel**. Inspect **Pretty**, **Raw** or the response **Headers**. Scroll with the wheel or drag the scrollbar. **Copy** requests a clipboard write for the visible tab using OSC 52, subject to terminal support and permissions.
4. Select **History** or click a recent request in the sidebar to reuse it without resending. **+ New** starts a fresh request. **Light** and **Dark** switch between the [Peri themes](PERI-NOTICE).
5. Open **Collection**, click **Browse** for a trusted local collection and optionally an environment file, then **Run**. The workbench runs the same `hopp test` command and shows its output and exit code. Use **Cancel**, **Back**, **Run again** or **Close** as needed.

**Quit** leaves the workbench. Tab and Shift+Tab move focus, Enter activates a focused button, Escape dismisses a popup and Ctrl+C exits. If mouse input is intercepted by a terminal multiplexer, enable its mouse support.

Requests time out after 30 seconds. The response preview is limited to 128 KiB and does not automatically follow redirects. History keeps up to 24 successful HTTP exchanges in memory, including the entered credentials and bodies. **Clear** in History drops these entries. Nothing is written to a history file.

### Build a terminal release

Use the Terminal CLI and TUI workflow on main. Leave publish disabled for a dry run. The build uses just the CLI, data model and scripting sandbox. Each runner installs its archive with mise and checks both commands before publication. Publishing uses the version in this package, then verifies installation again from GitHub Releases. The workflow does not publish to npm.

To reproduce from the repository root on a supported host with Node 22, pnpm, Python 3.12 and mise installed, run

```sh
pnpm --filter '@hoppscotch/cli...' install --frozen-lockfile
pnpm --filter @hoppscotch/cli test
node scripts/terminal/package.mjs ./artifacts
python3 scripts/terminal/check_archive.py ./artifacts/*.tar.gz
```

Use an empty output directory. If Node is installed without its license, set `NODE_LICENSE` to the LICENSE file for that specific Node.js release.

### **Commands:**

- `hopp tui [url]` opens the interactive workbench.
- `hopp test [options] [file]`: testing hoppscotch collection.json file

### **Usage:**

```bash
hopp [options or commands] arguments
```

### **Options:**

- `-v`, `--version`, `--ver`: see the current version of the CLI
- `-h`, `--help`: display help for command

## **Command Descriptions:**

1.  #### **`hopp -v` / `hopp --ver`**

    - Prints out the current version of the Hoppscotch CLI

2.  #### **`hopp -h` / `hopp --help`**

    - Displays the help text

3.  #### **`hopp test [options] <file_path_or_id>`**

    - Interactive CLI to accept Hoppscotch collection JSON path
    - Parses the collection JSON and executes each requests
    - Executes pre-request script.
    - Outputs the response of each request.
    - Executes and outputs test-script response.

    #### GraphQL support:

    Collections can freely mix REST and GraphQL requests — both run in
    collection order through the same pipeline (environment templating,
    the full auth surface, pre-request/test scripts, collection-level
    script inheritance, metrics, and reports).

    - GraphQL requests execute as GraphQL-over-HTTP: a `POST` with a JSON
      `{"query", "variables", "operationName"}` body.
    - The **first operation** in the document runs; for multi-operation
      documents its name is injected as `operationName` automatically.
    - Environment variables resolve anywhere in the request — URL, headers,
      the query (including a whole document stored in a variable), and
      **inside `variables`**, including bare non-string positions like
      `{ "count": <<n>> }`. Invalid `variables` JSON fails the request with
      an error instead of sending a broken body.
    - Test scripts assert on the GraphQL response body as parsed JSON, e.g.
      `pw.expect(pw.response.body.data.hello).toBe("world")`.
    - **Subscriptions cannot run** in a single HTTP round-trip: they are
      reported as request errors, the run continues, and the exit code is
      non-zero (matching the app's collection runner).

    Runnable examples live in
    [`src/__tests__/e2e/fixtures/`](./src/__tests__/e2e/fixtures/):
    `collections/mixed-rest-gql-coll.json` (REST + GraphQL, run with
    `--env environments/gql-envs.json`) and `collections/gql-coll.json`
    (GraphQL only). They run in CI against the public echo server at
    `https://echo.hoppscotch.io/graphql`.

    #### Options:

    ##### `-e, --env <file_path_or_id> `

    - Accepts path to env.json with contents in below format:

      ```json
      {
        "ENV1": "value1",
        "ENV2": "value2"
      }
      ```

    - You can now access those variables using `pw.env.get('<var_name>')`

      Taking the above example, `pw.env.get("ENV1")` will return `"value1"`

    #### `-d, --delay <delay_in_ms>`

    - Used to defer the execution of requests in a collection.

    #### `--token <access_token>`

    - Expects a personal access token to be passed for establishing connection with your Hoppscotch account.

    #### `--server <server_url>`

    - URL of your self-hosted instance, if your collections are on a self-hosted instance.

    #### `--reporter-junit [path]`

    - Expects a file path to store the JUnit Report.

    ##### `--iteration-count <no_of_iterations>`

    - Accepts the number of iterations to run the collection

    ##### `--iteration-data <file_path>`

    - Accepts the path to a CSV file with contents in the below format:

      ```text
      key1,key2,key3
      value1,value2,value3
      value4,value5,value6
      ```

      For every iteration the values will be replaced with the respective keys in the environment. For iteration 1 the value1,value2,value3 will be replaced and for iteration 2 value4,value5,value6 will be replaced and so on.

    #### `--legacy-sandbox`

    - Opt out from the experimental scripting sandbox.

## Versioning

The Hoppscotch CLI follows **pre-1.0 semantic versioning** conventions while in alpha (version `< 1.0.0`):

- **Feature releases** (e.g., `0.20.0` → `0.21.0`): New features, enhancements, or improvements
- **Patch releases** (e.g., `0.20.0` → `0.20.1`): Bug fixes, security patches, and minor improvements
- **Breaking changes** (e.g., `0.21.0` → `0.30.0`): Major version-like bumps for backwards-incompatible changes

> Once the CLI reaches stability and a mature feature set, we will transition to standard semantic versioning starting with `1.0.0`.

## Install

- Before you install Hoppscotch CLI you need to make sure you have the dependencies it requires to run.

  - **Windows & macOS**: You will need `node-gyp` installed. Find instructions here: https://github.com/nodejs/node-gyp
  - **Debian/Ubuntu derivatives**:
    ```sh
    sudo apt-get install python g++ build-essential
    ```
  - **Alpine Linux**:
    ```sh
    sudo apk add python3 make g++
    ```
  - **Amazon Linux (AMI)**
    ```sh
    sudo yum install gcc72 gcc72-c++
    ```
  - **Arch Linux**
    ```sh
    sudo pacman -S make gcc python
    ```
  - **RHEL/Fedora derivatives**:
    ```sh
    sudo dnf install python3 make gcc gcc-c++ zlib-devel brotli-devel openssl-devel libuv-devel
    ```

- Once the dependencies are installed, install [@hoppscotch/cli](https://www.npmjs.com/package/@hoppscotch/cli) from npm by running:
  ```
  npm i -g @hoppscotch/cli
  ```

## **Developing:**

1. Clone the repository, make sure you've installed latest [pnpm](https://pnpm.io).
2. `pnpm install`
3. Build required workspace dependencies (if needed):
   ```bash
   # These auto-build via postinstall hooks during 'pnpm install'
   # Rebuild manually only when you make changes to these packages:
   pnpm --filter @hoppscotch/data run build
   pnpm --filter @hoppscotch/js-sandbox run build
   ```
4. `cd packages/hoppscotch-cli`
5. `pnpm run build`
6. `sudo pnpm link --global`
7. Test the installation by executing `hopp`

## **Contributing:**

When contributing to this repository, please first discuss the change you wish to make via issue,
email, or any other method with the owners of this repository before making a change.

Please note we have a code of conduct, please follow it in all your interactions with the project.

## Pull Request Process

1. Ensure any install or build dependencies are removed before the end of the layer when doing a
   build.
2. Update the README.md with details of changes to the interface, this includes new environment
   variables, exposed ports, useful file locations and container parameters.
3. Increase the version numbers in any examples files and the README.md to the new version that this
   Pull Request would represent. The versioning scheme we use is [SemVer](https://semver.org).
4. You may merge the Pull Request once you have the sign-off of two other developers, or if you
   do not have permission to do that, you may request the second reviewer merge it for you.

## Set Up The Development Environment

1. After cloning the repository, execute the following commands:

   ```bash
   pnpm install
   # Build required workspace dependencies (if needed)
   # These auto-build via postinstall hooks during 'pnpm install'
   # Rebuild manually only when you make changes to these packages:
   pnpm --filter @hoppscotch/data run build
   pnpm --filter @hoppscotch/js-sandbox run build
   # Then build the CLI
   cd packages/hoppscotch-cli && pnpm run build
   ```

2. In order to test locally, you can use two types of package linking:

   1. The 'pnpm exec' way (preferred since it does not hamper your original installation of the CLI):

      ```bash
      pnpm link @hoppscotch/cli

      // Then to use or test the CLI:
      pnpm exec hopp

      // After testing, to remove the package linking:
      pnpm rm @hoppscotch/cli
      ```

   2. The 'global' way (warning: this might override the globally installed CLI, if exists):

      ```bash
      sudo pnpm link --global

      // Then to use or test the CLI:
      hopp

      // After testing, to remove the package linking:
      sudo pnpm rm --global @hoppscotch/cli
      ```

3. To use the Typescript watch scripts:

   ```bash
   pnpm run dev
   ```
