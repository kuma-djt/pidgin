# MAVLink message table

`adapters/src/mavlink_messages.rs` lists every message in MAVLink's `all` set (390, every dialect
whose message IDs do not clash): its ID, its CRC_EXTRA byte and its payload length without
extension fields. `ci/mavlink/messages.py` reads them out of `all/all.h` in
[mavlink/c_library_v2](https://github.com/mavlink/c_library_v2) at commit
`1cd6601ec16cab4f0201697f330f40dcfac285af`, the C code MAVLink generates from its public message
definitions.

The `tak` CI job checks the table against pymavlink, which reads the definitions on its own.

MAVLink's [COPYING](https://github.com/mavlink/mavlink/blob/master/COPYING) puts generated code
under this MIT license (its generator, which Pidgin does not use, is LGPL):

> Permission is hereby granted, free of charge, to any person obtaining a copy
> of the generated software (the "Generated Software"), to deal
> in the Generated Software without restriction, including without limitation the
> rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
> copies of the Generated Software, and to permit persons to whom the Generated
> Software is furnished to do so, subject to the following conditions:
>
> The above copyright notice and this permission notice shall be included in
> all copies or substantial portions of the Generated Software.
>
> THE GENERATED SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS
> OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
> FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT.  IN NO EVENT SHALL THE
> AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
> LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
> OUT OF OR IN CONNECTION WITH THE GENERATED SOFTWARE OR THE USE OR OTHER DEALINGS
> IN THE GENERATED SOFTWARE.
