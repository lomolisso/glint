# Add a protocol

A protocol is one directory in `crates/glint-drivers/src` and one line in `lib.rs`. No other code
changes, with two exceptions:

- A new kind of device, such as a headset, also needs its name in `DeviceType` in
  `glint-core/src/data.rs`.
- `glint setup` offers a coolant temperature only for `corsair-hub`. A second protocol with one needs a
  line in `sources` in `glint-cli/src/setup.rs`.

## 1. Write down the protocol

Before any code, note for every command its bytes, its purpose and your source. Mark what you
concluded rather than read. These questions decide the design:

| Question | Why it matters |
|---|---|
| How does the device return to its own behavior? | Without an answer the driver cannot control cooling |
| Which commands write permanent memory? | The driver sends them only for a picture or a stored setting that the user asked for |
| What does it cost to find out whether the device answers? | A probe that writes runs only after an exact match |
| What happens without traffic? | Decides whether a keepalive is needed |
| How does the device report an error? | glint checks every reply |

## 2. Create the driver

| File | Contents |
|---|---|
| `wire.rs` | Pure functions that build and read packets. No input or output |
| `mod.rs` | The `DRIVER` entry, the parameters and the conversation with the device |
| `tests.rs` | Test vectors, replayed recordings and the fixtures for the shared suite |

Then add the name of the directory to the `drivers!` list in `lib.rs`.

### The `DRIVER` entry

| Field | Meaning |
|---|---|
| `protocol` | The name that data files use |
| `probe` | `Passive`, `Read` or `Writes` |
| `release` | `Command`, `Snapshot`, `None`, or `Unneeded` if the device always runs by itself. Cooling needs `Command`, or it does not compile |
| `cooling` | Whether the driver controls fans or pumps |
| `risk` | A known risk the user must accept, or `None` |
| `max_fps` | How many frames per second the device and its bus can take, 30 if nothing speaks against it |
| `open` | Builds the device. Must not send anything |
| `check`, `schema` | `data::check::<Params>` and `data::schema::<Params>` |

### The device

Implement `Device`, and only the capabilities it has: `Lighting`, `Cooling`, `Sensors`, `Screen`,
`Panel` or `Settings`. The doc comments in
[`device.rs`](https://github.com/lomolisso/glint/blob/main/crates/glint-core/src/device.rs) are the
contract. The points that are easy to miss:

- `init` of a cooling driver writes 100 percent to every channel right after it enters software mode,
  before any light.
- `release` works on a new connection without `init`, after any failed command, and twice.
- `set_leds` refuses a frame of the wrong size.
- A stopped fan reads 0, never its last value.
- Wait with `pause` of the transport, not with `sleep`, so tests do not wait.
- Drivers never look at product IDs. Differences between products are parameters.

## 3. Test it

`cargo test -p glint-drivers` runs the shared suite on every driver that has fixtures. A `Fixture` has
three parts:

| Field | Contents |
|---|---|
| `file` | Text of a data file |
| `device` | A fake device that answers like the real one |
| `mark` | Explains a transfer: software mode, speeds, lights, release or permanent write |

The suite then checks that:

- opening sends nothing
- speeds come first, at 100 percent, and later match the request
- the device is released when any single transfer fails, and nothing follows the release
- release works after a crash, and twice
- short or random replies cause no panic
- no permanent write is sent, except for the stored setting that the fixture names in `store`
- that change works again after a failure at any of its steps

Add test vectors for `wire.rs`, and replay a [recording](recordings.md) if you have one.

## 4. Add the data file and the schema

Write a [data file](add-a-device.md#3-write-the-file) for each device, then create the JSON schema:

```console
$ GLINT_BLESS=1 cargo test -p glint-drivers
```

Then explain the protocol in [Protocols](../reference/protocols.md) and its parameters in
[Data files](../reference/data-files.md#parameters). A test looks for both.

## 5. Credit your source

Name ported projects and their license in the first lines of `mod.rs`, and on the
[credits page](../credits.md). If your driver differs from its source on purpose, say where and why.
