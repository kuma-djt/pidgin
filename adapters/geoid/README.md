# Geoid data

`egm96-15.pgm` is the EGM96 geoid on a 15-minute grid, as GeographicLib publishes it for its
`Geoid` class, unchanged: [egm96-15.tar.bz2](https://sourceforge.net/projects/geographiclib/files/geoids-distrib/egm96-15.tar.bz2)
(sha256 `8b1ebad1ebae0a045502d0edb9cc51553da1d3914f01e07470c11b3bed75048e`), file
`geoids/egm96-15.pgm` (sha256 `2a12f13b6df65cdea52432c7fa1b43f34b007148eb817bf032af5af710905caa`).
EGM96 is the joint NASA GSFC and NIMA (now NGA) geopotential model, released to the public
domain; GeographicLib's grids are distributed under the MIT/X11 licence. The format and the
interpolation error of each grid are in GeographicLib's
[geoid documentation](https://geographiclib.sourceforge.io/C++/doc/geoid.html): for this grid
read bilinearly, at most 1.152 m and 40 mm RMS from EGM96 itself.

The `tak` CI job fetches the tarball, checks its hash, checks this file is the same bytes, and
compares Pidgin's MSL to HAE conversion at every position it sends with GeographicLib's
`GeoidEval` reading that file.
