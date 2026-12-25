# Code and knowledge from other projects

Steel has the BSD 2-Clause License (see `LICENSE`). Some parts come from the
projects below. No code comes from GPL or LGPL projects.

## Baš Čelik

<https://github.com/ubavic/bas-celik>, MIT License.

Used in `crates/steel-card`: the card commands, the files, the field tags, the
certificate file format and the order of the address parts.

```
Copyright (c) 2023 - 2026 Nikola Ubavić
```

## Chitach

<https://github.com/vahidzekic/Chitach>, MIT License.

Used in `crates/steel-card` and `crates/steel-virtual-card`: test cases, the
handling of the status words `61xx` and `6Cxx`, and the model of a virtual card.

```
Copyright (c) 2026 Vahid Zekic
```

## eKarta

<https://github.com/vladbabic/ekarta>, MIT License.

Used in `crates/steel-card` and `crates/steel-virtual-card`: notes about the
behaviour of the card (change of the PIN, no selection between the PIN check and
the signature).

Used in `crates/steel-bridge`: the SmartBox messages and codes, the form of the
XML signature, and the text form of certificate names with one test case.

```
Copyright (c) 2026 Vladimir Babić
```

## epoxy

<https://github.com/semyon2105/epoxy>, MIT License.

Used in `crates/steel-bridge`: how to tell a login from a tax form.

```
Copyright (c) 2026 Semyon Ivanov
```

## srb-id-pkcs11

<https://github.com/ubavic/srb-id-pkcs11>, the Unlicense (public domain).

Used in `crates/steel-card` and `crates/steel-virtual-card`: the format of the
index, object and public key files that connect a certificate with its key.

A copy of its source is in `vendor/srb-id-pkcs11/`, with its licence. Steel
builds the PKCS#11 module for the browser from it, with the changes in
`vendor/patches/`.

## pcsc-z and base-z

<https://github.com/ubavic/pcsc-z> (a fork of
<https://github.com/kofi-q/pcsc-z>) and <https://github.com/kofi-q/base-z>, MIT
License.

Copies of their sources are in `vendor/zig-packages/`, with their licences. The
PKCS#11 module contains code from them. `base-z` also has a changed copy of the
documentation tool of Zig (`src/autodoc/`, MIT License, Zig contributors), which
the module does not contain.

```
Copyright (c) Nana Kofi Ohene-Adu
```

## Zig

The PKCS#11 module contains parts of the Zig standard library, MIT License.

```
Copyright (c) Zig contributors
```

## MIT License

This text applies to the MIT projects above, each with its copyright line.

```
Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```
