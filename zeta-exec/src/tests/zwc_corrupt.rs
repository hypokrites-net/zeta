// Damaged .zwc files. The fixtures and the outcomes in ROWS come from the zsh
// 5.9.999.3-test fork. Files zeta writes carry its own version, and the text
// for conflicting options is that of zsh 5.9.3.
use std::io::{Cursor, Read, Seek, SeekFrom};

/// Dump files written by the fork, in hexadecimal.
const VALID: [(&str, &str); 4] = [
    (
        "good",
        "
        0706050400800000352e392e3939392e332d7465737400000000000000000000000000000000000000000000
        00000000130000003200000000000000240000000700000000000000666e0013410200000218000083000000
        8600000000000000db940300dbdc040019000000000000007072696e74009e6f6b3a8c319e00000004050607
        02800000352e392e3939392e332d746573740000000000000000000000000000000000000000000000000000
        000000130000003200000000000000240000000700000000666e000000000241000018020000008300000086
        00000000000394db0004dcdb00000019000000007072696e74009e6f6b3a8c319e000000",
    ),
    (
        "multi",
        "
        0706050400cc0000352e392e3939392e332d7465737400000000000000000000000000000000000000000000
        000000001b0000003200000000000000240000000700000000000000666e001b280000002900000000000000
        1c00000008000000100000007375622f666e32004102000002180000830000008600000000000000db940300
        dbdc040019000000000000007072696e74009e6f6b3a8c319e00000041020000021000008300000046000000
        0000000018000000000000007072696e74007365636f6e64000000000405060702cc0000352e392e3939392e
        332d7465737400000000000000000000000000000000000000000000000000000000001b0000003200000000
        000000240000000700000000666e00000000002800000029000000000000001c00000008000000107375622f
        666e32000000024100001802000000830000008600000000000394db0004dcdb00000019000000007072696e
        74009e6f6b3a8c319e000000000002410000100200000083000000460000000000000018000000007072696e
        74007365636f6e6400000000",
    ),
    (
        "mapped",
        "
        07060504017c0000352e392e3939392e332d7465737400000000000000000000000000000000000000000000
        000000001400000029000000000000001c00000008000000100000007375622f666e32004102000002100000
        83000000460000000000000018000000000000007072696e74007365636f6e640000000004050607037c0000
        352e392e3939392e332d74657374000000000000000000000000000000000000000000000000000000000014
        00000029000000000000001c00000008000000107375622f666e320000000241000010020000008300000046
        0000000000000018000000007072696e74007365636f6e6400000000",
    ),
    (
        "rich",
        "
        0706050400680100352e392e3939392e332d7465737400000000000000000000000000000000000000000000
        00000000140000001601000000000000ec00000008000000000000007269636800140000418c000002000000
        eb0100000100000000000000070000000e000000000000000000000041020000021800004300000086000000
        00000000db940300dbdc040019000000000000004100000022100000c300000046000000540000000a030000
        02100000c300000046000000540000002b8c010041000000024800000301000011080000b1070000411e0000
        04000000d20d00002b8c01004102000002240000230100000400000046000000540000001a03000003010000
        46000000540000002203000041020000420d0000430100002600000070000000020e00000500000013000000
        880000000000000068656c706572007072696e74009e696e3a8c319e0068656c7065720066616c7365002078
        203d2034200000000405060702680100352e392e3939392e332d746573740000000000000000000000000000
        000000000000000000000000000000140000011600000000000000ec00000008000000007269636800000000
        00008c4100000002000001eb0000000100000000000000070000000e00000000000000000000024100001802
        000000430000008600000000000394db0004dcdb00000019000000000000004100001022000000c300000046
        000000540000030a00001002000000c3000000460000005400018c2b00000041000048020000010300000811
        000007b100001e410000000400000dd200018c2b000002410000240200000123000000040000004600000054
        0000031a000001030000004600000054000003220000024100000d4200000143000000260000007000000e02
        0000000500000013000000880000000068656c706572007072696e74009e696e3a8c319e0068656c70657200
        66616c7365002078203d203420000000",
    ),
];

/// A name, the valid file it starts from and what happens to it: `cut=`
/// gives a new length, `swap` exchanges the halves, the rest are bytes
/// written at an offset.
const DAMAGED: &str = "
empty good cut=0
magic good cut=4
short good cut=51
bare good cut=52
halfdir good cut=74
nobody good cut=76
halfbody good cut=100
firsthalf good cut=128
text good 0=666f7265
wrong good 8=302e3000
future good 8=352e392e3939392e3900
noversion good 8=78787878787878787878787878787878787878787878787878787878787878787878787878787878
flipped good swap
foreign good swap 4=00 132=02
foreignbad good swap 4=00 132=02 176=ffffffff
noorder good 128=00000000
flippedcut good swap cut=140
flippedfar good swap 5=ffffff
flippedbad good swap 128=00000000
nodir good 48=0d000000
dirzero good 48=00000000
dirshort good 48=0c000000
dirlong good 48=00100000
dirhuge good 48=ffffffff
dirwrap good 48=00000040
patterns good 56=0d000000
patternsok good 56=0c000000
patternshuge good 56=00000040
lenlong good 52=00100000
lenmax good 52=ffffff7f
startfar good 48=13000000 76=ffffffff
hlenzero good 64=00000000
hlenshort good 64=06000000
hlenlong good 64=ff000000
ksh good 68=01000000
both good 68=03000000
richcut rich cut=200
multitail multi 96=00000000
multistart multi 76=00100000
multistartmax multi 76=ffffffff
multipatterns multi 84=ff000000
multilen multi 80=ffff0000
multilast multi 92=ff000000
";

/// Script, status, output and errors of the fork.
const ROWS: &str = r#"
zcompile -t empty :: 1 ::  :: zsh:zcompile:1: invalid zwc file: empty.zwc\n
zcompile -t empty fn :: 1 ::  :: zsh:zcompile:1: invalid zwc file: empty.zwc\n
autoload -w empty && print marked :: 1 ::  :: zsh:autoload:1: invalid zwc file: empty.zwc\n
fpath=(empty.zwc .); autoload fn; fn arg :: 0 :: ok:arg\n ::
fpath=(empty.zwc); autoload fn; fn arg :: 1 ::  :: zsh:1: fn: function definition file not found\n
fpath=(empty); autoload fn; fn arg :: 0 :: ok:arg\n ::
fpath=(s/empty); autoload fn; fn arg :: 0 :: ok:arg\n ::
source ./s/empty/fn arg :: 0 :: ok:arg\n ::
zcompile -t magic :: 1 ::  :: zsh:zcompile:1: invalid zwc file: magic.zwc\n
zcompile -t magic fn :: 1 ::  :: zsh:zcompile:1: invalid zwc file: magic.zwc\n
autoload -w magic && print marked :: 1 ::  :: zsh:autoload:1: invalid zwc file: magic.zwc\n
fpath=(magic.zwc .); autoload fn; fn arg :: 0 :: ok:arg\n ::
fpath=(magic.zwc); autoload fn; fn arg :: 1 ::  :: zsh:1: fn: function definition file not found\n
fpath=(magic); autoload fn; fn arg :: 0 :: ok:arg\n ::
fpath=(s/magic); autoload fn; fn arg :: 0 :: ok:arg\n ::
source ./s/magic/fn arg :: 0 :: ok:arg\n ::
zcompile -t short :: 1 ::  :: zsh:zcompile:1: invalid zwc file: short.zwc\n
zcompile -t short fn :: 1 ::  :: zsh:zcompile:1: invalid zwc file: short.zwc\n
autoload -w short && print marked :: 1 ::  :: zsh:autoload:1: invalid zwc file: short.zwc\n
fpath=(short.zwc .); autoload fn; fn arg :: 0 :: ok:arg\n ::
fpath=(short.zwc); autoload fn; fn arg :: 1 ::  :: zsh:1: fn: function definition file not found\n
fpath=(short); autoload fn; fn arg :: 0 :: ok:arg\n ::
fpath=(s/short); autoload fn; fn arg :: 0 :: ok:arg\n ::
source ./s/short/fn arg :: 0 :: ok:arg\n ::
zcompile -t bare :: 1 ::  :: zsh:zcompile:1: invalid zwc file: bare.zwc\n
zcompile -t bare fn :: 1 ::  :: zsh:zcompile:1: invalid zwc file: bare.zwc\n
autoload -w bare && print marked :: 1 ::  :: zsh:autoload:1: invalid zwc file: bare.zwc\n
fpath=(bare.zwc .); autoload fn; fn arg :: 0 :: ok:arg\n :: zsh:1: invalid zwc file: bare.zwc\n
fpath=(bare.zwc); autoload fn; fn arg :: 1 ::  :: zsh:1: invalid zwc file: bare.zwc\nzsh:1: fn: function definition file not found\n
fpath=(bare); autoload fn; fn arg :: 0 :: ok:arg\n :: zsh:1: invalid zwc file: bare.zwc\n
fpath=(s/bare); autoload fn; fn arg :: 0 :: ok:arg\n :: zsh:1: invalid zwc file: s/bare/fn.zwc\n
source ./s/bare/fn arg :: 0 :: ok:arg\n :: zsh:1: invalid zwc file: ./s/bare/fn.zwc\n
zcompile -t halfdir :: 1 ::  :: zsh:zcompile:1: invalid zwc file: halfdir.zwc\n
zcompile -t halfdir fn :: 1 ::  :: zsh:zcompile:1: invalid zwc file: halfdir.zwc\n
autoload -w halfdir && print marked :: 1 ::  :: zsh:autoload:1: invalid zwc file: halfdir.zwc\n
fpath=(halfdir.zwc .); autoload fn; fn arg :: 0 :: ok:arg\n :: zsh:1: invalid zwc file: halfdir.zwc\n
fpath=(halfdir.zwc); autoload fn; fn arg :: 1 ::  :: zsh:1: invalid zwc file: halfdir.zwc\nzsh:1: fn: function definition file not found\n
fpath=(halfdir); autoload fn; fn arg :: 0 :: ok:arg\n :: zsh:1: invalid zwc file: halfdir.zwc\n
fpath=(s/halfdir); autoload fn; fn arg :: 0 :: ok:arg\n :: zsh:1: invalid zwc file: s/halfdir/fn.zwc\n
source ./s/halfdir/fn arg :: 0 :: ok:arg\n :: zsh:1: invalid zwc file: ./s/halfdir/fn.zwc\n
zcompile -t nobody :: 0 :: zwc file (read) for zsh-5.9.999.3-test\nfn\n ::
zcompile -t nobody fn :: 0 ::  ::
autoload -w nobody && print marked :: 0 :: marked\n ::
fpath=(nobody.zwc .); autoload fn; fn arg :: 0 :: ok:arg\n ::
fpath=(nobody.zwc); autoload fn; fn arg :: 1 ::  :: zsh:1: fn: function definition file not found\n
fpath=(nobody); autoload fn; fn arg :: 0 :: ok:arg\n ::
fpath=(s/nobody); autoload fn; fn arg :: 0 :: ok:arg\n ::
source ./s/nobody/fn arg :: 0 :: ok:arg\n ::
zcompile -t halfbody :: 0 :: zwc file (read) for zsh-5.9.999.3-test\nfn\n ::
zcompile -t halfbody fn :: 0 ::  ::
autoload -w halfbody && print marked :: 0 :: marked\n ::
fpath=(halfbody.zwc .); autoload fn; fn arg :: 0 :: ok:arg\n ::
fpath=(halfbody.zwc); autoload fn; fn arg :: 1 ::  :: zsh:1: fn: function definition file not found\n
fpath=(halfbody); autoload fn; fn arg :: 0 :: ok:arg\n ::
fpath=(s/halfbody); autoload fn; fn arg :: 0 :: ok:arg\n ::
source ./s/halfbody/fn arg :: 0 :: ok:arg\n ::
zcompile -t firsthalf :: 0 :: zwc file (read) for zsh-5.9.999.3-test\nfn\n ::
zcompile -t firsthalf fn :: 0 ::  ::
autoload -w firsthalf && print marked :: 0 :: marked\n ::
fpath=(firsthalf.zwc .); autoload fn; fn arg :: 0 :: ok:arg\n ::
fpath=(firsthalf.zwc); autoload fn; fn arg :: 0 :: ok:arg\n ::
fpath=(firsthalf); autoload fn; fn arg :: 0 :: ok:arg\n ::
fpath=(s/firsthalf); autoload fn; fn arg :: 0 :: ok:arg\n ::
source ./s/firsthalf/fn arg :: 0 :: ok:arg\n ::
zcompile -t text :: 1 ::  :: zsh:zcompile:1: invalid zwc file: text.zwc\n
zcompile -t text fn :: 1 ::  :: zsh:zcompile:1: invalid zwc file: text.zwc\n
autoload -w text && print marked :: 1 ::  :: zsh:autoload:1: invalid zwc file: text.zwc\n
fpath=(text.zwc .); autoload fn; fn arg :: 0 :: ok:arg\n ::
fpath=(text.zwc); autoload fn; fn arg :: 1 ::  :: zsh:1: fn: function definition file not found\n
fpath=(text); autoload fn; fn arg :: 0 :: ok:arg\n ::
fpath=(s/text); autoload fn; fn arg :: 0 :: ok:arg\n ::
source ./s/text/fn arg :: 0 :: ok:arg\n ::
zcompile -t wrong :: 1 ::  :: zsh:zcompile:1: zwc file has wrong version (zsh-0.0): wrong.zwc\n
zcompile -t wrong fn :: 1 ::  :: zsh:zcompile:1: zwc file has wrong version (zsh-0.0): wrong.zwc\n
autoload -w wrong && print marked :: 1 ::  :: zsh:autoload:1: zwc file has wrong version (zsh-0.0): wrong.zwc\n
fpath=(wrong.zwc .); autoload fn; fn arg :: 0 :: ok:arg\n ::
fpath=(wrong.zwc); autoload fn; fn arg :: 1 ::  :: zsh:1: fn: function definition file not found\n
fpath=(wrong); autoload fn; fn arg :: 0 :: ok:arg\n ::
fpath=(s/wrong); autoload fn; fn arg :: 0 :: ok:arg\n ::
source ./s/wrong/fn arg :: 0 :: ok:arg\n ::
zcompile -t future :: 1 ::  :: zsh:zcompile:1: zwc file has wrong version (zsh-5.9.999.9): future.zwc\n
zcompile -t future fn :: 1 ::  :: zsh:zcompile:1: zwc file has wrong version (zsh-5.9.999.9): future.zwc\n
autoload -w future && print marked :: 1 ::  :: zsh:autoload:1: zwc file has wrong version (zsh-5.9.999.9): future.zwc\n
fpath=(future.zwc .); autoload fn; fn arg :: 0 :: ok:arg\n ::
fpath=(future.zwc); autoload fn; fn arg :: 1 ::  :: zsh:1: fn: function definition file not found\n
fpath=(future); autoload fn; fn arg :: 0 :: ok:arg\n ::
fpath=(s/future); autoload fn; fn arg :: 0 :: ok:arg\n ::
source ./s/future/fn arg :: 0 :: ok:arg\n ::
zcompile -t noversion :: 1 ::  :: zsh:zcompile:1: zwc file has wrong version (zsh-xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx^S): noversion.zwc\n
zcompile -t noversion fn :: 1 ::  :: zsh:zcompile:1: zwc file has wrong version (zsh-xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx^S): noversion.zwc\n
autoload -w noversion && print marked :: 1 ::  :: zsh:autoload:1: zwc file has wrong version (zsh-xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx^S): noversion.zwc\n
fpath=(noversion.zwc .); autoload fn; fn arg :: 0 :: ok:arg\n ::
fpath=(noversion.zwc); autoload fn; fn arg :: 1 ::  :: zsh:1: fn: function definition file not found\n
fpath=(noversion); autoload fn; fn arg :: 0 :: ok:arg\n ::
fpath=(s/noversion); autoload fn; fn arg :: 0 :: ok:arg\n ::
source ./s/noversion/fn arg :: 0 :: ok:arg\n ::
zcompile -t flipped :: 0 :: zwc file (read) for zsh-5.9.999.3-test\nfn\n ::
zcompile -t flipped fn :: 0 ::  ::
autoload -w flipped && print marked :: 0 :: marked\n ::
zcompile -t foreign :: 0 :: zwc file (read) for zsh-5.9.999.3-test\nfn\n ::
zcompile -t foreign fn :: 0 ::  ::
autoload -w foreign && print marked :: 0 :: marked\n ::
fpath=(foreign.zwc .); autoload fn; fn arg :: 0 :: ok:arg\n ::
fpath=(foreign.zwc); autoload fn; fn arg :: 0 :: ok:arg\n ::
fpath=(foreign); autoload fn; fn arg :: 0 :: ok:arg\n ::
fpath=(s/foreign); autoload fn; fn arg :: 0 :: ok:arg\n ::
source ./s/foreign/fn arg :: 0 :: ok:arg\n ::
zcompile -t foreignbad :: 1 ::  :: zsh:zcompile:1: invalid zwc file: foreignbad.zwc\n
zcompile -t foreignbad fn :: 1 ::  :: zsh:zcompile:1: invalid zwc file: foreignbad.zwc\n
autoload -w foreignbad && print marked :: 1 ::  :: zsh:autoload:1: invalid zwc file: foreignbad.zwc\n
fpath=(foreignbad.zwc .); autoload fn; fn arg :: 0 :: ok:arg\n :: zsh:1: invalid zwc file: foreignbad.zwc\n
fpath=(foreignbad.zwc); autoload fn; fn arg :: 1 ::  :: zsh:1: invalid zwc file: foreignbad.zwc\nzsh:1: fn: function definition file not found\n
fpath=(foreignbad); autoload fn; fn arg :: 0 :: ok:arg\n :: zsh:1: invalid zwc file: foreignbad.zwc\n
fpath=(s/foreignbad); autoload fn; fn arg :: 0 :: ok:arg\n :: zsh:1: invalid zwc file: s/foreignbad/fn.zwc\n
source ./s/foreignbad/fn arg :: 0 :: ok:arg\n :: zsh:1: invalid zwc file: ./s/foreignbad/fn.zwc\n
zcompile -t noorder :: 0 :: zwc file (read) for zsh-5.9.999.3-test\nfn\n ::
zcompile -t noorder fn :: 0 ::  ::
autoload -w noorder && print marked :: 0 :: marked\n ::
fpath=(noorder.zwc .); autoload fn; fn arg :: 0 :: ok:arg\n ::
fpath=(noorder.zwc); autoload fn; fn arg :: 0 :: ok:arg\n ::
fpath=(noorder); autoload fn; fn arg :: 0 :: ok:arg\n ::
fpath=(s/noorder); autoload fn; fn arg :: 0 :: ok:arg\n ::
source ./s/noorder/fn arg :: 0 :: ok:arg\n ::
zcompile -t flippedcut :: 1 ::  :: zsh:zcompile:1: invalid zwc file: flippedcut.zwc\n
zcompile -t flippedcut fn :: 1 ::  :: zsh:zcompile:1: invalid zwc file: flippedcut.zwc\n
autoload -w flippedcut && print marked :: 1 ::  :: zsh:autoload:1: invalid zwc file: flippedcut.zwc\n
fpath=(flippedcut.zwc .); autoload fn; fn arg :: 0 :: ok:arg\n :: zsh:1: invalid zwc file: flippedcut.zwc\n
fpath=(flippedcut.zwc); autoload fn; fn arg :: 1 ::  :: zsh:1: invalid zwc file: flippedcut.zwc\nzsh:1: fn: function definition file not found\n
fpath=(flippedcut); autoload fn; fn arg :: 0 :: ok:arg\n :: zsh:1: invalid zwc file: flippedcut.zwc\n
fpath=(s/flippedcut); autoload fn; fn arg :: 0 :: ok:arg\n :: zsh:1: invalid zwc file: s/flippedcut/fn.zwc\n
source ./s/flippedcut/fn arg :: 0 :: ok:arg\n :: zsh:1: invalid zwc file: ./s/flippedcut/fn.zwc\n
zcompile -t flippedfar :: 1 ::  :: zsh:zcompile:1: invalid zwc file: flippedfar.zwc\n
zcompile -t flippedfar fn :: 1 ::  :: zsh:zcompile:1: invalid zwc file: flippedfar.zwc\n
autoload -w flippedfar && print marked :: 1 ::  :: zsh:autoload:1: invalid zwc file: flippedfar.zwc\n
fpath=(flippedfar.zwc .); autoload fn; fn arg :: 0 :: ok:arg\n :: zsh:1: invalid zwc file: flippedfar.zwc\n
fpath=(flippedfar.zwc); autoload fn; fn arg :: 1 ::  :: zsh:1: invalid zwc file: flippedfar.zwc\nzsh:1: fn: function definition file not found\n
fpath=(flippedfar); autoload fn; fn arg :: 0 :: ok:arg\n :: zsh:1: invalid zwc file: flippedfar.zwc\n
fpath=(s/flippedfar); autoload fn; fn arg :: 0 :: ok:arg\n :: zsh:1: invalid zwc file: s/flippedfar/fn.zwc\n
source ./s/flippedfar/fn arg :: 0 :: ok:arg\n :: zsh:1: invalid zwc file: ./s/flippedfar/fn.zwc\n
zcompile -t dirzero :: 1 ::  :: zsh:zcompile:1: invalid zwc file: dirzero.zwc\n
zcompile -t dirzero fn :: 1 ::  :: zsh:zcompile:1: invalid zwc file: dirzero.zwc\n
autoload -w dirzero && print marked :: 1 ::  :: zsh:autoload:1: invalid zwc file: dirzero.zwc\n
fpath=(dirzero.zwc .); autoload fn; fn arg :: 0 :: ok:arg\n :: zsh:1: invalid zwc file: dirzero.zwc\n
fpath=(dirzero.zwc); autoload fn; fn arg :: 1 ::  :: zsh:1: invalid zwc file: dirzero.zwc\nzsh:1: fn: function definition file not found\n
fpath=(dirzero); autoload fn; fn arg :: 0 :: ok:arg\n :: zsh:1: invalid zwc file: dirzero.zwc\n
fpath=(s/dirzero); autoload fn; fn arg :: 0 :: ok:arg\n :: zsh:1: invalid zwc file: s/dirzero/fn.zwc\n
source ./s/dirzero/fn arg :: 0 :: ok:arg\n :: zsh:1: invalid zwc file: ./s/dirzero/fn.zwc\n
zcompile -t dirshort :: 1 ::  :: zsh:zcompile:1: invalid zwc file: dirshort.zwc\n
zcompile -t dirshort fn :: 1 ::  :: zsh:zcompile:1: invalid zwc file: dirshort.zwc\n
autoload -w dirshort && print marked :: 1 ::  :: zsh:autoload:1: invalid zwc file: dirshort.zwc\n
fpath=(dirshort.zwc .); autoload fn; fn arg :: 0 :: ok:arg\n :: zsh:1: invalid zwc file: dirshort.zwc\n
fpath=(dirshort.zwc); autoload fn; fn arg :: 1 ::  :: zsh:1: invalid zwc file: dirshort.zwc\nzsh:1: fn: function definition file not found\n
fpath=(dirshort); autoload fn; fn arg :: 0 :: ok:arg\n :: zsh:1: invalid zwc file: dirshort.zwc\n
fpath=(s/dirshort); autoload fn; fn arg :: 0 :: ok:arg\n :: zsh:1: invalid zwc file: s/dirshort/fn.zwc\n
source ./s/dirshort/fn arg :: 0 :: ok:arg\n :: zsh:1: invalid zwc file: ./s/dirshort/fn.zwc\n
zcompile -t dirlong :: 1 ::  :: zsh:zcompile:1: invalid zwc file: dirlong.zwc\n
zcompile -t dirlong fn :: 1 ::  :: zsh:zcompile:1: invalid zwc file: dirlong.zwc\n
autoload -w dirlong && print marked :: 1 ::  :: zsh:autoload:1: invalid zwc file: dirlong.zwc\n
fpath=(dirlong.zwc .); autoload fn; fn arg :: 0 :: ok:arg\n :: zsh:1: invalid zwc file: dirlong.zwc\n
fpath=(dirlong.zwc); autoload fn; fn arg :: 1 ::  :: zsh:1: invalid zwc file: dirlong.zwc\nzsh:1: fn: function definition file not found\n
fpath=(dirlong); autoload fn; fn arg :: 0 :: ok:arg\n :: zsh:1: invalid zwc file: dirlong.zwc\n
fpath=(s/dirlong); autoload fn; fn arg :: 0 :: ok:arg\n :: zsh:1: invalid zwc file: s/dirlong/fn.zwc\n
source ./s/dirlong/fn arg :: 0 :: ok:arg\n :: zsh:1: invalid zwc file: ./s/dirlong/fn.zwc\n
zcompile -t dirhuge :: 1 ::  :: zsh:zcompile:1: invalid zwc file: dirhuge.zwc\n
zcompile -t dirhuge fn :: 1 ::  :: zsh:zcompile:1: invalid zwc file: dirhuge.zwc\n
autoload -w dirhuge && print marked :: 1 ::  :: zsh:autoload:1: invalid zwc file: dirhuge.zwc\n
fpath=(dirhuge.zwc .); autoload fn; fn arg :: 0 :: ok:arg\n :: zsh:1: invalid zwc file: dirhuge.zwc\n
fpath=(dirhuge.zwc); autoload fn; fn arg :: 1 ::  :: zsh:1: invalid zwc file: dirhuge.zwc\nzsh:1: fn: function definition file not found\n
fpath=(dirhuge); autoload fn; fn arg :: 0 :: ok:arg\n :: zsh:1: invalid zwc file: dirhuge.zwc\n
fpath=(s/dirhuge); autoload fn; fn arg :: 0 :: ok:arg\n :: zsh:1: invalid zwc file: s/dirhuge/fn.zwc\n
source ./s/dirhuge/fn arg :: 0 :: ok:arg\n :: zsh:1: invalid zwc file: ./s/dirhuge/fn.zwc\n
zcompile -t dirwrap :: 1 ::  :: zsh:zcompile:1: invalid zwc file: dirwrap.zwc\n
zcompile -t dirwrap fn :: 1 ::  :: zsh:zcompile:1: invalid zwc file: dirwrap.zwc\n
autoload -w dirwrap && print marked :: 1 ::  :: zsh:autoload:1: invalid zwc file: dirwrap.zwc\n
fpath=(dirwrap.zwc .); autoload fn; fn arg :: 0 :: ok:arg\n :: zsh:1: invalid zwc file: dirwrap.zwc\n
fpath=(dirwrap.zwc); autoload fn; fn arg :: 1 ::  :: zsh:1: invalid zwc file: dirwrap.zwc\nzsh:1: fn: function definition file not found\n
fpath=(dirwrap); autoload fn; fn arg :: 0 :: ok:arg\n :: zsh:1: invalid zwc file: dirwrap.zwc\n
fpath=(s/dirwrap); autoload fn; fn arg :: 0 :: ok:arg\n :: zsh:1: invalid zwc file: s/dirwrap/fn.zwc\n
source ./s/dirwrap/fn arg :: 0 :: ok:arg\n :: zsh:1: invalid zwc file: ./s/dirwrap/fn.zwc\n
zcompile -t patterns :: 0 :: zwc file (read) for zsh-5.9.999.3-test\nfn\n ::
zcompile -t patterns fn :: 0 ::  ::
autoload -w patterns && print marked :: 0 :: marked\n ::
fpath=(patterns.zwc .); autoload fn; fn arg :: 0 :: ok:arg\n :: zsh:1: patterns.zwc: invalid description: fn\n
fpath=(patterns.zwc); autoload fn; fn arg :: 1 ::  :: zsh:1: patterns.zwc: invalid description: fn\nzsh:1: fn: function definition file not found\n
fpath=(patterns); autoload fn; fn arg :: 0 :: ok:arg\n :: zsh:1: patterns.zwc: invalid description: fn\n
fpath=(s/patterns); autoload fn; fn arg :: 0 :: ok:arg\n :: zsh:1: s/patterns/fn.zwc: invalid description: fn\n
source ./s/patterns/fn arg :: 0 :: ok:arg\n :: zsh:1: ./s/patterns/fn.zwc: invalid description: fn\n
zcompile -t patternsok :: 0 :: zwc file (read) for zsh-5.9.999.3-test\nfn\n ::
zcompile -t patternsok fn :: 0 ::  ::
autoload -w patternsok && print marked :: 0 :: marked\n ::
fpath=(patternsok.zwc .); autoload fn; fn arg :: 0 :: ok:arg\n ::
fpath=(patternsok.zwc); autoload fn; fn arg :: 0 :: ok:arg\n ::
fpath=(patternsok); autoload fn; fn arg :: 0 :: ok:arg\n ::
fpath=(s/patternsok); autoload fn; fn arg :: 0 :: ok:arg\n ::
source ./s/patternsok/fn arg :: 0 :: ok:arg\n ::
zcompile -t patternshuge :: 0 :: zwc file (read) for zsh-5.9.999.3-test\nfn\n ::
zcompile -t patternshuge fn :: 0 ::  ::
autoload -w patternshuge && print marked :: 0 :: marked\n ::
fpath=(patternshuge.zwc .); autoload fn; fn arg :: 0 :: ok:arg\n :: zsh:1: patternshuge.zwc: invalid description: fn\n
fpath=(patternshuge.zwc); autoload fn; fn arg :: 1 ::  :: zsh:1: patternshuge.zwc: invalid description: fn\nzsh:1: fn: function definition file not found\n
fpath=(patternshuge); autoload fn; fn arg :: 0 :: ok:arg\n :: zsh:1: patternshuge.zwc: invalid description: fn\n
fpath=(s/patternshuge); autoload fn; fn arg :: 0 :: ok:arg\n :: zsh:1: s/patternshuge/fn.zwc: invalid description: fn\n
source ./s/patternshuge/fn arg :: 0 :: ok:arg\n :: zsh:1: ./s/patternshuge/fn.zwc: invalid description: fn\n
zcompile -t lenlong :: 0 :: zwc file (read) for zsh-5.9.999.3-test\nfn\n ::
zcompile -t lenlong fn :: 0 ::  ::
autoload -w lenlong && print marked :: 0 :: marked\n ::
fpath=(lenlong.zwc .); autoload fn; fn arg :: 0 :: ok:arg\n ::
fpath=(lenlong.zwc); autoload fn; fn arg :: 1 ::  :: zsh:1: fn: function definition file not found\n
fpath=(lenlong); autoload fn; fn arg :: 0 :: ok:arg\n ::
fpath=(s/lenlong); autoload fn; fn arg :: 0 :: ok:arg\n ::
source ./s/lenlong/fn arg :: 0 :: ok:arg\n ::
zcompile -t lenmax :: 0 :: zwc file (read) for zsh-5.9.999.3-test\nfn\n ::
zcompile -t lenmax fn :: 0 ::  ::
autoload -w lenmax && print marked :: 0 :: marked\n ::
fpath=(lenmax.zwc .); autoload fn; fn arg :: 0 :: ok:arg\n ::
fpath=(lenmax.zwc); autoload fn; fn arg :: 1 ::  :: zsh:1: fn: function definition file not found\n
fpath=(lenmax); autoload fn; fn arg :: 0 :: ok:arg\n ::
fpath=(s/lenmax); autoload fn; fn arg :: 0 :: ok:arg\n ::
source ./s/lenmax/fn arg :: 0 :: ok:arg\n ::
zcompile -t startfar :: 0 :: zwc file (read) for zsh-5.9.999.3-test\nfn\n ::
zcompile -t startfar fn :: 0 ::  ::
autoload -w startfar && print marked :: 0 :: marked\n ::
zcompile -t hlenlong :: 0 :: zwc file (read) for zsh-5.9.999.3-test\nfn\n ::
zcompile -t hlenlong fn :: 0 ::  ::
autoload -w hlenlong && print marked :: 0 :: marked\n ::
fpath=(hlenlong.zwc .); autoload fn; fn arg :: 0 :: ok:arg\n ::
fpath=(hlenlong.zwc); autoload fn; fn arg :: 0 :: ok:arg\n ::
fpath=(hlenlong); autoload fn; fn arg :: 0 :: ok:arg\n ::
fpath=(s/hlenlong); autoload fn; fn arg :: 0 :: ok:arg\n ::
source ./s/hlenlong/fn arg :: 0 :: ok:arg\n ::
zcompile -t ksh :: 0 :: zwc file (read) for zsh-5.9.999.3-test\nfn\n ::
zcompile -t ksh fn :: 0 ::  ::
autoload -w ksh && print marked :: 0 :: marked\n ::
fpath=(ksh.zwc .); autoload fn; fn arg :: 1 :: ok:arg\n :: zsh:1: fn: function not defined by file\n
fpath=(ksh.zwc); autoload fn; fn arg :: 1 :: ok:arg\n :: zsh:1: fn: function not defined by file\n
fpath=(ksh); autoload fn; fn arg :: 1 :: ok:arg\n :: zsh:1: fn: function not defined by file\n
fpath=(s/ksh); autoload fn; fn arg :: 1 :: ok:arg\n :: zsh:1: fn: function not defined by file\n
source ./s/ksh/fn arg :: 0 :: ok:arg\n ::
zcompile -t both :: 0 :: zwc file (read) for zsh-5.9.999.3-test\nfn\n ::
zcompile -t both fn :: 0 ::  ::
autoload -w both && print marked :: 0 :: marked\n ::
fpath=(both.zwc .); autoload fn; fn arg :: 1 :: ok:arg\n :: zsh:1: fn: function not defined by file\n
fpath=(both.zwc); autoload fn; fn arg :: 1 :: ok:arg\n :: zsh:1: fn: function not defined by file\n
fpath=(both); autoload fn; fn arg :: 1 :: ok:arg\n :: zsh:1: fn: function not defined by file\n
fpath=(s/both); autoload fn; fn arg :: 1 :: ok:arg\n :: zsh:1: fn: function not defined by file\n
source ./s/both/fn arg :: 0 :: ok:arg\n ::
zcompile -t richcut :: 0 :: zwc file (read) for zsh-5.9.999.3-test\nrich\n ::
zcompile -t richcut fn :: 1 ::  ::
autoload -w richcut && print marked :: 0 :: marked\n ::
fpath=(richcut.zwc .); autoload fn; fn arg :: 0 :: ok:arg\n ::
fpath=(richcut.zwc); autoload fn; fn arg :: 1 ::  :: zsh:1: fn: function definition file not found\n
fpath=(richcut); autoload fn; fn arg :: 0 :: ok:arg\n ::
fpath=(s/richcut); autoload fn; fn arg :: 0 :: ok:arg\n ::
source ./s/richcut/fn arg :: 0 :: ok:arg\n ::
zcompile -t multitail :: 0 :: zwc file (read) for zsh-5.9.999.3-test\nfn\nsub/fn2\n ::
zcompile -t multitail fn :: 0 ::  ::
autoload -w multitail && print marked :: 0 :: marked\n ::
fpath=(multitail.zwc .); autoload fn; fn arg :: 0 :: ok:arg\n ::
fpath=(multitail.zwc); autoload fn; fn arg :: 0 :: ok:arg\n ::
fpath=(multitail); autoload fn; fn arg :: 0 :: ok:arg\n ::
fpath=(s/multitail); autoload fn; fn arg :: 0 :: ok:arg\n ::
source ./s/multitail/fn arg :: 0 :: ok:arg\n ::
zcompile -t multistart :: 0 :: zwc file (read) for zsh-5.9.999.3-test\nfn\nsub/fn2\n ::
zcompile -t multistart fn :: 0 ::  ::
autoload -w multistart && print marked :: 0 :: marked\n ::
fpath=(multistart.zwc .); autoload fn; fn arg :: 0 :: ok:arg\n ::
fpath=(multistart.zwc); autoload fn; fn arg :: 0 :: ok:arg\n ::
fpath=(multistart); autoload fn; fn arg :: 0 :: ok:arg\n ::
fpath=(s/multistart); autoload fn; fn arg :: 0 :: ok:arg\n ::
source ./s/multistart/fn arg :: 0 :: ok:arg\n ::
zcompile -t multistartmax :: 0 :: zwc file (read) for zsh-5.9.999.3-test\nfn\nsub/fn2\n ::
zcompile -t multistartmax fn :: 0 ::  ::
autoload -w multistartmax && print marked :: 0 :: marked\n ::
fpath=(multistartmax.zwc .); autoload fn; fn arg :: 0 :: ok:arg\n ::
fpath=(multistartmax.zwc); autoload fn; fn arg :: 0 :: ok:arg\n ::
fpath=(multistartmax); autoload fn; fn arg :: 0 :: ok:arg\n ::
fpath=(s/multistartmax); autoload fn; fn arg :: 0 :: ok:arg\n ::
source ./s/multistartmax/fn arg :: 0 :: ok:arg\n ::
zcompile -t multipatterns :: 0 :: zwc file (read) for zsh-5.9.999.3-test\nfn\nsub/fn2\n ::
zcompile -t multipatterns fn :: 0 ::  ::
autoload -w multipatterns && print marked :: 0 :: marked\n ::
fpath=(multipatterns.zwc .); autoload fn; fn arg :: 0 :: ok:arg\n ::
fpath=(multipatterns.zwc); autoload fn; fn arg :: 0 :: ok:arg\n ::
fpath=(multipatterns); autoload fn; fn arg :: 0 :: ok:arg\n ::
fpath=(s/multipatterns); autoload fn; fn arg :: 0 :: ok:arg\n ::
source ./s/multipatterns/fn arg :: 0 :: ok:arg\n ::
zcompile -t multilen :: 0 :: zwc file (read) for zsh-5.9.999.3-test\nfn\nsub/fn2\n ::
zcompile -t multilen fn :: 0 ::  ::
autoload -w multilen && print marked :: 0 :: marked\n ::
fpath=(multilen.zwc .); autoload fn; fn arg :: 0 :: ok:arg\n ::
fpath=(multilen.zwc); autoload fn; fn arg :: 0 :: ok:arg\n ::
fpath=(multilen); autoload fn; fn arg :: 0 :: ok:arg\n ::
fpath=(s/multilen); autoload fn; fn arg :: 0 :: ok:arg\n ::
source ./s/multilen/fn arg :: 0 :: ok:arg\n ::
zcompile -t multilast :: 0 :: zwc file (read) for zsh-5.9.999.3-test\nfn\nsub/fn2\n ::
zcompile -t multilast fn :: 0 ::  ::
autoload -w multilast && print marked :: 0 :: marked\n ::
fpath=(multilast.zwc .); autoload fn; fn arg :: 0 :: ok:arg\n ::
fpath=(multilast.zwc); autoload fn; fn arg :: 0 :: ok:arg\n ::
fpath=(multilast); autoload fn; fn arg :: 0 :: ok:arg\n ::
fpath=(s/multilast); autoload fn; fn arg :: 0 :: ok:arg\n ::
source ./s/multilast/fn arg :: 0 :: ok:arg\n ::
zcompile -t absent :: 1 ::  :: zsh:zcompile:1: can't open zwc file: absent.zwc\n
zcompile -t absent.zwc :: 1 ::  :: zsh:zcompile:1: can't open zwc file: absent.zwc\n
zcompile -t absent fn :: 1 ::  :: zsh:zcompile:1: can't open zwc file: absent.zwc\n
autoload -w absent :: 1 ::  :: zsh:autoload:1: can't open zwc file: absent.zwc\n
autoload -w absent.zwc :: 1 ::  :: zsh:autoload:1: can't open zwc file: absent.zwc\n
autoload -w absent good; print $? :: 0 :: 0\n :: zsh:autoload:1: can't open zwc file: absent.zwc\n
autoload -w good absent; print $? :: 0 :: 1\n :: zsh:autoload:1: can't open zwc file: absent.zwc\n
autoload -w; print $? :: 0 :: 0\n ::
autoload +X -w halfbody; print $? :: 0 :: 1\n :: zsh:1: fn: function definition file not found\n
zcompile -t good :: 0 :: zwc file (read) for zsh-5.9.999.3-test\nfn\n ::
zcompile -t good.zwc :: 0 :: zwc file (read) for zsh-5.9.999.3-test\nfn\n ::
zcompile -t good fn :: 0 ::  ::
zcompile -t good ./fn :: 1 ::  ::
zcompile -t good missing :: 1 ::  ::
zcompile -t good fn missing :: 1 ::  ::
zcompile -t good missing fn :: 1 ::  ::
zcompile -t multi :: 0 :: zwc file (read) for zsh-5.9.999.3-test\nfn\nsub/fn2\n ::
zcompile -t multi fn fn2 :: 0 ::  ::
zcompile -t multi sub/fn2 :: 1 ::  ::
zcompile -t mapped :: 0 :: zwc file (mapped) for zsh-5.9.999.3-test\nsub/fn2\n ::
zcompile -t mapped fn2 :: 0 ::  ::
zcompile -t sub :: 1 ::  :: zsh:zcompile:1: can't open zwc file: sub.zwc\n
fpath=(rich.zwc); autoload rich; rich arg; print $x :: 0 :: in:a\nin:arg\nin:d\n\n ::
fpath=(richcut.zwc); autoload rich; rich arg :: 1 ::  :: zsh:1: rich: function definition file not found\n
zcompile fn; fpath=(good/fn); autoload fn; fn arg :: 1 ::  :: zsh:1: fn: function definition file not found\n
zcompile -t s.zwc :: 1 ::  :: zsh:zcompile:1: can't open zwc file: s.zwc\n
fpath=(good.zwc); autoload fn; fn arg :: 0 :: ok:arg\n ::
fpath=(multi.zwc); autoload fn2; fn2 :: 0 :: second\n ::
fpath=(mapped.zwc); autoload fn2; fn2 :: 0 :: second\n ::
fpath=(good.zwc multi.zwc); autoload fn2; fn2 :: 0 :: second\n ::
fpath=(good.zwc); autoload other; other :: 1 ::  :: zsh:1: other: function definition file not found\n
fpath=(patterns.zwc wrong.zwc good.zwc); autoload fn; fn arg :: 0 :: ok:arg\n :: zsh:1: patterns.zwc: invalid description: fn\n
fpath=(patterns.zwc); autoload fn; fn; print $? :: 0 :: 1\n :: zsh:1: patterns.zwc: invalid description: fn\nzsh:1: fn: function definition file not found\n
fpath=(patterns.zwc); autoload +X fn; print $? :: 0 :: 1\n :: zsh:1: patterns.zwc: invalid description: fn\nzsh:1: fn: function definition file not found\n
fpath=(patterns.zwc .); autoload +X fn; print $? :: 0 :: 0\n :: zsh:1: patterns.zwc: invalid description: fn\n
fpath=(multipatterns.zwc); autoload fn fn2; fn arg; fn2 :: 1 :: ok:arg\n :: zsh:1: multipatterns.zwc: invalid description: fn2\nzsh:1: fn2: function definition file not found\n
fpath=(multistartmax.zwc); autoload fn fn2; fn arg; fn2 :: 1 :: ok:arg\n :: zsh:1: fn2: function definition file not found\n
fpath=(multitail.zwc); autoload fn2; fn2 :: 1 ::  :: zsh:1: fn2: function definition file not found\n
zcompile -t multitail fn2 :: 1 ::  ::
zcompile -t multipatterns fn2 :: 0 ::  ::
fpath=(patterns.zwc); autoload fn; zcompile -a out fn; print $? :: 0 :: 1\n :: zsh:1: patterns.zwc: invalid description: fn\nzsh:zcompile:1: can't load function: fn\n
fpath=(good.zwc); autoload fn; zcompile -a out fn; zcompile -t out :: 0 :: zwc file (read) for zsh-5.9.3\nfn\n ::
setopt kshautoload; fpath=(good.zwc); autoload fn; zcompile -a out fn; zcompile -t out :: 0 :: zwc file (read) for zsh-5.9.3\nfn\n :: zsh:zcompile:1: functions will use zsh style autoloading\n
autoload $PWD/s/patterns/fn; fn arg 2>/dev/null :: 0 :: ok:arg\n ::
fn() { print old }; fpath=(patterns.zwc .); unfunction fn; autoload fn; fn arg :: 0 :: ok:arg\n :: zsh:1: patterns.zwc: invalid description: fn\n
zcompile -R pack fn; zcompile -t pack :: 0 :: zwc file (read) for zsh-5.9.3\nfn\n ::
zcompile -M pack fn; zcompile -t pack :: 0 :: zwc file (mapped) for zsh-5.9.3\nfn\n ::
zcompile -z pack fn; zcompile -t pack fn :: 0 ::  ::
zcompile -MR pack fn :: 1 ::  :: zsh:zcompile:1: illegal combination of options\n
zcompile -zk pack fn :: 1 ::  :: zsh:zcompile:1: illegal combination of options\n
zcompile -m pack fn :: 1 ::  :: zsh:zcompile:1: illegal combination of options\n
zcompile -ck pack fn :: 1 ::  :: zsh:zcompile:1: illegal combination of options\n
zcompile -cU pack fn :: 1 ::  :: zsh:zcompile:1: illegal combination of options\n
zcompile -c pack missing :: 1 ::  :: zsh:zcompile:1: unknown function: missing\n
zcompile -t :: 1 ::  :: zsh:zcompile:1: too few arguments\n
zcompile :: 1 ::  :: zsh:zcompile:1: too few arguments\n
zcompile -t -- good fn :: 0 ::  ::
zcompile -- -dash fn; zcompile -t -- -dash :: 0 :: zwc file (read) for zsh-5.9.3\nfn\n ::
zcompile pack missing :: 1 ::  :: zsh:zcompile:1: can't open file: missing\n
zcompile -R fn && zcompile -t fn :: 0 :: zwc file (read) for zsh-5.9.3\nfn\n ::
autoload -w good; autoload -w text || print recovered :: 0 :: recovered\n :: zsh:autoload:1: invalid zwc file: text.zwc\n
zcompile -t good fn; zcompile -t wrong fn :: 1 ::  :: zsh:zcompile:1: zwc file has wrong version (zsh-0.0): wrong.zwc\n
"#;

/// Here the fork reads outside the file or never returns, or takes other
/// bytes for the code and runs nothing. These are our own outcomes.
const UNDEFINED_IN_ZSH: &str = r#"
fpath=(flipped.zwc .); autoload fn; fn arg :: 0 :: ok:arg\n ::
fpath=(flipped.zwc); autoload fn; fn arg :: 0 :: ok:arg\n ::
fpath=(flipped); autoload fn; fn arg :: 0 :: ok:arg\n ::
fpath=(s/flipped); autoload fn; fn arg :: 0 :: ok:arg\n ::
source ./s/flipped/fn arg :: 0 :: ok:arg\n ::
zcompile -t flippedbad :: 1 ::  :: zsh:zcompile:1: invalid zwc file: flippedbad.zwc\n
zcompile -t flippedbad fn :: 1 ::  :: zsh:zcompile:1: invalid zwc file: flippedbad.zwc\n
autoload -w flippedbad && print marked :: 1 ::  :: zsh:autoload:1: invalid zwc file: flippedbad.zwc\n
fpath=(flippedbad.zwc .); autoload fn; fn arg :: 0 :: ok:arg\n :: zsh:1: invalid zwc file: flippedbad.zwc\n
fpath=(flippedbad.zwc); autoload fn; fn arg :: 1 ::  :: zsh:1: invalid zwc file: flippedbad.zwc\nzsh:1: fn: function definition file not found\n
fpath=(flippedbad); autoload fn; fn arg :: 0 :: ok:arg\n :: zsh:1: invalid zwc file: flippedbad.zwc\n
fpath=(s/flippedbad); autoload fn; fn arg :: 0 :: ok:arg\n :: zsh:1: invalid zwc file: s/flippedbad/fn.zwc\n
source ./s/flippedbad/fn arg :: 0 :: ok:arg\n :: zsh:1: invalid zwc file: ./s/flippedbad/fn.zwc\n
zcompile -t nodir :: 1 ::  :: zsh:zcompile:1: invalid zwc file: nodir.zwc\n
zcompile -t nodir fn :: 1 ::  :: zsh:zcompile:1: invalid zwc file: nodir.zwc\n
autoload -w nodir && print marked :: 1 ::  :: zsh:autoload:1: invalid zwc file: nodir.zwc\n
fpath=(nodir.zwc .); autoload fn; fn arg :: 0 :: ok:arg\n :: zsh:1: invalid zwc file: nodir.zwc\n
fpath=(nodir.zwc); autoload fn; fn arg :: 1 ::  :: zsh:1: invalid zwc file: nodir.zwc\nzsh:1: fn: function definition file not found\n
fpath=(nodir); autoload fn; fn arg :: 0 :: ok:arg\n :: zsh:1: invalid zwc file: nodir.zwc\n
fpath=(s/nodir); autoload fn; fn arg :: 0 :: ok:arg\n :: zsh:1: invalid zwc file: s/nodir/fn.zwc\n
source ./s/nodir/fn arg :: 0 :: ok:arg\n :: zsh:1: invalid zwc file: ./s/nodir/fn.zwc\n
fpath=(startfar.zwc .); autoload fn; fn arg :: 0 :: ok:arg\n ::
fpath=(startfar.zwc); autoload fn; fn arg :: 1 ::  :: zsh:1: startfar.zwc: invalid or unsupported wordcode: fn\n
fpath=(startfar); autoload fn; fn arg :: 0 :: ok:arg\n ::
fpath=(s/startfar); autoload fn; fn arg :: 0 :: ok:arg\n ::
source ./s/startfar/fn arg :: 0 :: ok:arg\n :: zsh:1: ./s/startfar/fn.zwc: invalid description: fn\n
zcompile -t hlenzero :: 1 ::  :: zsh:zcompile:1: invalid zwc file: hlenzero.zwc\n
zcompile -t hlenzero fn :: 1 ::  :: zsh:zcompile:1: invalid zwc file: hlenzero.zwc\n
autoload -w hlenzero && print marked :: 1 ::  :: zsh:autoload:1: invalid zwc file: hlenzero.zwc\n
fpath=(hlenzero.zwc .); autoload fn; fn arg :: 0 :: ok:arg\n :: zsh:1: invalid zwc file: hlenzero.zwc\n
fpath=(hlenzero.zwc); autoload fn; fn arg :: 1 ::  :: zsh:1: invalid zwc file: hlenzero.zwc\nzsh:1: fn: function definition file not found\n
fpath=(hlenzero); autoload fn; fn arg :: 0 :: ok:arg\n :: zsh:1: invalid zwc file: hlenzero.zwc\n
fpath=(s/hlenzero); autoload fn; fn arg :: 0 :: ok:arg\n :: zsh:1: invalid zwc file: s/hlenzero/fn.zwc\n
source ./s/hlenzero/fn arg :: 0 :: ok:arg\n :: zsh:1: invalid zwc file: ./s/hlenzero/fn.zwc\n
zcompile -t hlenshort :: 1 ::  :: zsh:zcompile:1: invalid zwc file: hlenshort.zwc\n
zcompile -t hlenshort fn :: 1 ::  :: zsh:zcompile:1: invalid zwc file: hlenshort.zwc\n
autoload -w hlenshort && print marked :: 1 ::  :: zsh:autoload:1: invalid zwc file: hlenshort.zwc\n
fpath=(hlenshort.zwc .); autoload fn; fn arg :: 0 :: ok:arg\n :: zsh:1: invalid zwc file: hlenshort.zwc\n
fpath=(hlenshort.zwc); autoload fn; fn arg :: 1 ::  :: zsh:1: invalid zwc file: hlenshort.zwc\nzsh:1: fn: function definition file not found\n
fpath=(hlenshort); autoload fn; fn arg :: 0 :: ok:arg\n :: zsh:1: invalid zwc file: hlenshort.zwc\n
fpath=(s/hlenshort); autoload fn; fn arg :: 0 :: ok:arg\n :: zsh:1: invalid zwc file: s/hlenshort/fn.zwc\n
source ./s/hlenshort/fn arg :: 0 :: ok:arg\n :: zsh:1: invalid zwc file: ./s/hlenshort/fn.zwc\n
"#;

fn valid(name: &str) -> Vec<u8> {
    let (_, hex) = VALID.iter().find(|(n, _)| *n == name).unwrap();
    bytes(&hex.split_whitespace().collect::<String>())
}

fn bytes(hex: &str) -> Vec<u8> {
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect()
}

fn damaged(line: &str) -> (&str, Vec<u8>) {
    let mut words = line.split_whitespace();
    let name = words.next().unwrap();
    let mut file = valid(words.next().unwrap());
    for change in words {
        if change == "swap" {
            let half = file.len() / 2;
            file.rotate_left(half);
        } else if let Some(len) = change.strip_prefix("cut=") {
            file.truncate(len.parse().unwrap());
        } else {
            let (at, hex) = change.split_once('=').unwrap();
            let (at, new) = (at.parse::<usize>().unwrap(), bytes(hex));
            file[at..at + new.len()].copy_from_slice(&new);
        }
    }
    (name, file)
}

/// Every file is there as a digest `NAME.zwc` beside a directory `NAME`, and
/// as the compiled form of `s/NAME/fn`.
fn fixtures(root: &std::path::Path) {
    let print = "print -r -- \"ok:$1\"\n";
    let write = |name: &str, text: &[u8]| {
        let path = root.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    write("fn", print.as_bytes());
    write("sub/fn2", b"print second\n");
    let files = VALID.iter().map(|(name, _)| (*name, valid(name)));
    for (name, file) in files.chain(DAMAGED.trim().lines().map(damaged)) {
        write(&format!("{name}/fn"), print.as_bytes());
        write(&format!("s/{name}/fn"), print.as_bytes());
        write(&format!("{name}.zwc"), &file);
        write(&format!("s/{name}/fn.zwc"), &file);
    }
}

fn check(rows: &str) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fixtures(root);
    let unescape = |text: &str| text.replace("\\n", "\n");
    let mut wrong = Vec::new();
    for row in rows.trim().lines() {
        let fields: Vec<_> = row.split(" ::").map(str::trim_start).collect();
        let [script, status, out, err] = fields.as_slice() else {
            panic!("{row}");
        };
        let got = crate::tests::eval_at(script, root);
        let want = (status.parse().unwrap(), unescape(out), unescape(err));
        if (got.0.last, &got.1, &got.2) != (want.0, &want.1, &want.2) {
            wrong.push(format!("{script}\n  want {want:?}\n  got  {got:?}"));
        }
        // Undo what the scripts write.
        for name in ["pack.zwc", "out.zwc", "-dash.zwc", "fn.zwc"] {
            let _ = std::fs::remove_file(root.join(name));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn damaged_files_give_the_errors_of_zsh() {
    check(ROWS);
}

#[test]
fn files_zsh_cannot_survive_are_refused() {
    check(UNDEFINED_IN_ZSH);
}

/// What a lookup does with the bytes of a file, for every function in it.
fn load(file: &[u8]) -> usize {
    let mut file = Cursor::new(file);
    let Ok(digest) = super::read_directory(&mut file) else {
        return 0;
    };
    let names: usize = digest.entries.iter().map(|e| e.label.len()).sum();
    assert!(names < file.get_ref().len());
    let mut loaded = 0;
    for entry in &digest.entries {
        for (base, order) in [
            (digest.base, u32::from_le_bytes as fn([u8; 4]) -> u32),
            (digest.other, u32::from_be_bytes),
        ] {
            if let Ok(program) = entry.program(&mut file, base, order)
                && let Some(source) = program.decode(true)
            {
                assert!(source.len() <= super::MAX_SOURCE);
                loaded += 1;
            }
        }
    }
    loaded
}

struct Random(u64);

impl Random {
    fn below(&mut self, end: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % end as u64) as usize
    }

    fn mutate(&mut self, file: &mut Vec<u8>) {
        for _ in 0..=self.below(3) {
            if file.len() < 8 {
                return;
            }
            let at = self.below(file.len() - 4);
            let word = at & !3;
            match self.below(7) {
                0 => file[at] ^= 1 << self.below(8),
                1 => file[at] = self.below(256) as u8,
                2 => {
                    let edge = [0, 1, 6, 7, 0x7fff_ffff, u32::MAX, file.len() as u32];
                    let edge = edge[self.below(edge.len())].to_le_bytes();
                    file[word..word + 4].copy_from_slice(&edge);
                }
                // The directory and the start of the code are the small part
                // of a file where a change matters most.
                3 | 4 => {
                    let word = (48 + self.below(48)).min(file.len() - 4) & !3;
                    let small = (self.below(64) as u32).to_le_bytes();
                    file[word..word + 4].copy_from_slice(&small);
                }
                5 => file.truncate(at),
                _ => {
                    let to = self.below(file.len());
                    file.copy_within(at..at + 4, to.min(at));
                }
            }
        }
    }
}

#[test]
fn mutated_files_never_break_the_reader() {
    let mut random = Random(0x1674);
    let seeds: Vec<_> = VALID.iter().map(|(name, _)| valid(name)).collect();
    // Both copies of every function are readable to begin with.
    assert_eq!(
        seeds.iter().map(|s| load(s)).collect::<Vec<_>>(),
        [2, 4, 2, 2]
    );
    let mut loaded = 0;
    for round in 0..40_000 {
        let mut file = seeds[round % seeds.len()].clone();
        random.mutate(&mut file);
        loaded += load(&file);
    }
    // Neither everything nor nothing got past the checks.
    assert!((10_000..90_000).contains(&loaded), "{loaded}");

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for round in 0..200 {
        let mut file = seeds[round % seeds.len()].clone();
        random.mutate(&mut file);
        std::fs::write(root.join("x.zwc"), file).unwrap();
        // Load the function without running it.
        let (status, ..) = crate::tests::eval_at(
            "{ zcompile -t x; fpath=(x.zwc); autoload +X fn fn2 rich } >out 2>&1",
            root,
        );
        assert!(matches!(status.last, 0 | 1), "{round}: {}", status.last);
    }
}

/// A file without an end, which fails the test that reads too much of it.
struct Endless {
    head: Vec<u8>,
    at: u64,
    served: usize,
}

impl Read for Endless {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        for byte in buf.iter_mut() {
            *byte = self.head.get(self.at as usize).copied().unwrap_or(1);
            self.at += 1;
        }
        self.served += buf.len();
        assert!(self.served < 3 * super::MAX_HALF, "unbounded read");
        Ok(buf.len())
    }
}

impl Seek for Endless {
    fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
        let SeekFrom::Start(at) = to else {
            unreachable!();
        };
        self.at = at;
        Ok(at)
    }
}

#[test]
fn claimed_lengths_do_not_decide_how_much_is_read() {
    let endless = |name: &str| {
        let line = DAMAGED.lines().find(|l| l.starts_with(name)).unwrap();
        Endless {
            head: damaged(line).1,
            at: 0,
            served: 0,
        }
    };
    for name in ["dirhuge ", "dirwrap "] {
        assert!(super::read_directory(&mut endless(name)).is_err(), "{name}");
    }
    let mut file = endless("lenmax ");
    let digest = super::read_directory(&mut file).ok().unwrap();
    let program = digest.entries[0].program(&mut file, 0, u32::from_le_bytes);
    assert!(program.is_err());
}

#[test]
fn names_end_inside_their_own_entry() {
    // Each of these names would run to the end of the directory.
    let count = 90_000_u32;
    let mut file = valid("good")[..super::HEADER].to_vec();
    for i in 0..count {
        for word in [if i == 0 { 12 + count * 7 } else { 0 }, 0, 0, 0, 7, 0] {
            file.extend(word.to_le_bytes());
        }
        file.extend(b"name");
    }
    *file.last_mut().unwrap() = 0;
    assert!(super::read_directory(&mut Cursor::new(file)).is_err());
}

#[test]
fn decoded_text_and_nesting_are_bounded() {
    // Every argument is the same long string.
    let words = 100;
    let mut program = super::Program {
        code: vec![0x241, 2 | ((words + 2) << 10), 0x43, 6 | (words << 5)],
        strings: vec![b'x'; 1 << 20],
    };
    program.strings.push(0);
    program.code.extend((0..words).map(|_| 0));
    program.code.push(0);
    let mut decoder = super::Decoder {
        code: &program.code,
        strings: &program.strings,
        base: -2,
        protect: true,
    };
    let mut text = super::Text::default();
    assert!(decoder.list(&mut text, 0).is_none());
    assert!(text.bytes.len() <= super::MAX_SOURCE + (2 << 20));
    assert!(program.decode(true).is_none());
    // `case x in x|x|... ) ;; esac`
    let mut patterns = super::Program {
        code: vec![
            0x241,
            2 | ((2 * words + 6) << 10),
            0x43,
            16 | (2 * words + 4) << 8,
            0,
        ],
        strings: program.strings.clone(),
    };
    patterns
        .code
        .extend([16 | 1 << 5 | (2 * words + 2) << 8, words]);
    patterns.code.extend((0..2 * words).map(|_| 0));
    patterns.code.extend([0, 0]);
    let mut decoder = super::Decoder {
        code: &patterns.code,
        strings: &patterns.strings,
        base: -2,
        protect: true,
    };
    let mut text = super::Text::default();
    assert!(decoder.list(&mut text, 0).is_none());
    assert!(text.bytes.len() <= super::MAX_SOURCE + (2 << 20));
    patterns.strings.drain(..(1 << 20) - 9);
    assert!(patterns.decode(true).is_some());
    program.strings.drain(..(1 << 20) - 9);
    assert_eq!(program.decode(true).unwrap().len(), 3 + 10 * words as usize);

    // `f() { f() { ... } }`, deeper than any stack.
    let nested = |depth: u32| {
        let mut code = Vec::new();
        for level in (0..depth).rev() {
            let size = level * 10 + 7;
            code.extend([0x641 | ((size + 2) << 11), 1, 11 | (size << 5)]);
            code.extend([1, u32::from(b'f') << 3 | 2, 0, 0, 0, 0]);
        }
        code.resize(code.len() + depth as usize + 1, 0);
        super::Program {
            code,
            strings: Vec::new(),
        }
    };
    let deep = nested(3).decode(true);
    assert_eq!(deep.unwrap(), b"f() { f() { f() { }; }; }; \n");
    assert!(nested(100_000).decode(true).is_none());
}

#[test]
fn jump_lengths_agree_with_the_code() {
    let mut file = Cursor::new(valid("rich"));
    let digest = super::read_directory(&mut file).ok().unwrap();
    let program = || {
        let entry = &digest.entries[0];
        let mut file = Cursor::new(valid("rich"));
        entry
            .program(&mut file, 0, u32::from_le_bytes)
            .ok()
            .unwrap()
    };
    assert!(program().decode(true).is_some());
    // The first statement is a definition. Its header says where it ends.
    for (at, change) in [(0, 1 << 11), (2, 1 << 5)] {
        let mut changed = program();
        changed.code[at] = changed.code[at].wrapping_add(change);
        assert!(changed.decode(true).is_none(), "{at}");
    }
}

#[test]
fn a_file_may_shrink_between_directory_and_program() {
    let whole = valid("good");
    let digest = super::read_directory(&mut Cursor::new(&whole))
        .ok()
        .unwrap();
    for end in 0..whole.len() {
        let mut rest = Cursor::new(&whole[..end]);
        let program = digest.entries[0].program(&mut rest, digest.base, u32::from_le_bytes);
        assert_eq!(program.is_ok(), end >= 126, "{end}");
    }
}

#[test]
fn the_newer_of_digest_and_function_file_is_used() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir(root.join("lib")).unwrap();
    std::fs::write(root.join("lib/fn"), "print digest\n").unwrap();
    let compile = |script: &str| {
        let (status, _, err) = crate::tests::eval_at(script, root);
        assert_eq!((status.last, err.as_str()), (0, ""));
    };
    compile("zcompile lib.zwc lib/fn");
    std::fs::write(root.join("lib/fn"), "print single\n").unwrap();
    compile("zcompile lib/fn");
    let start = std::time::SystemTime::now();
    let age = |name: &str, seconds| {
        std::fs::File::options()
            .write(true)
            .open(root.join(name))
            .unwrap()
            .set_modified(start - std::time::Duration::from_secs(seconds))
            .unwrap();
    };
    age("lib/fn", 90);
    // The fork prints the same for these times.
    for (digest, single, expected) in [(20, 40, "digest\n"), (40, 20, "single\n")] {
        age("lib.zwc", digest);
        age("lib/fn.zwc", single);
        for script in ["fpath=(lib); autoload fn; fn", "autoload $PWD/lib/fn; fn"] {
            let (_, out, err) = crate::tests::eval_at(script, root);
            assert_eq!((out.as_str(), err.as_str()), (expected, ""), "{script}");
        }
    }
}

#[test]
fn files_of_every_version_with_this_wordcode_load() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let file = |version: &str| {
        let mut file = valid("good");
        for half in [0, file.len() / 2] {
            let field = &mut file[half + 8..half + super::HEADER];
            field.fill(0);
            field[..version.len()].copy_from_slice(version.as_bytes());
        }
        std::fs::write(root.join("v.zwc"), file).unwrap();
        let script = "zcompile -t v; fpath=(v.zwc); autoload fn; fn arg";
        let (status, out, err) = crate::tests::eval_at(script, root);
        (status.last, out, err)
    };
    for version in ["5.9", "5.9.1", "5.9.2", "5.9.3", "5.9.999.3-test"] {
        let listing = format!("zwc file (read) for zsh-{version}\nfn\nok:arg\n");
        assert_eq!(file(version), (0, listing, String::new()));
    }
    for version in ["5.8.1", "5.9.4", "5.9.3.1", "5.9.1.2-test", ""] {
        let (status, out, err) = file(version);
        assert_eq!((status, out.as_str()), (1, ""), "{version}");
        let refused = format!("zwc file has wrong version (zsh-{version}): v.zwc\n");
        assert!(err.contains(&refused), "{err}");
    }
    // Our own files carry the version the shell reports.
    std::fs::write(root.join("fn"), "print mine\n").unwrap();
    let (_, out, _) = crate::tests::eval_at("zcompile fn; zcompile -t fn", root);
    assert_eq!(
        out,
        format!("zwc file (read) for zsh-{}\nfn\n", crate::ZSH_VERSION)
    );
}

#[test]
fn autoload_w_loads_from_the_named_file() {
    // The fork marks the functions and then looks for them in fpath.
    let dir = tempfile::tempdir().unwrap();
    fixtures(dir.path());
    let (status, out, err) = crate::tests::eval_at(
        "autoload -w multi wrong good; print $?; fn arg; fn2",
        dir.path(),
    );
    assert_eq!(
        (status.last, out.as_str(), err.as_str()),
        (
            0,
            "0\nok:arg\nsecond\n",
            "zsh:autoload:1: zwc file has wrong version (zsh-0.0): wrong.zwc\n"
        )
    );
}

#[cfg(unix)]
#[expect(unsafe_code)]
#[test]
fn a_pipe_is_not_waited_for() {
    use std::os::unix::ffi::OsStrExt;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("pipe.zwc");
    let name = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
    // SAFETY: name is a live, NUL-terminated path inside the temporary directory.
    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
    let (status, _, err) = crate::tests::eval_at("zcompile -t pipe", dir.path());
    assert_eq!(
        (status.last, err.as_str()),
        (1, "zsh:zcompile:1: invalid zwc file: pipe.zwc\n")
    );
}
