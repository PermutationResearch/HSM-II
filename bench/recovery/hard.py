"""Original bounded integer puzzles. Each C body has a separately expressed oracle."""
from random import Random

TASK = """Recover each unsigned probe(x), 0 <= x <= 4095. For each give prediction at query,
one rule valid on every input, and one relevant instruction's decimal offset and hex.
Rule is a string containing a Python function BODY ending in return (no def).
Use integer literals, variables, simple name assignments, if/else, for i in range(...)
(up to 64 iterations, no nesting), break, continue, return, conditional expressions,
+ - * // % & | ^ ~ << >>, comparisons, and/or/not, abs, min, max. No imports,
arrays, +=, tuple assignments or other calls. Python integer semantics, // floors,
shifts 0..63, intermediate magnitudes below 2**96. Max 2400 characters and 700 AST nodes.
Use null to abstain. Assembly rows give address, decimal file offset, hex, mnemonic.
Any pseudocode is an inference. Answer with a JSON object keyed by the four probe IDs.
Each value has prediction (integer), rule (multiline string), offset (integer), hex (string)."""


def fixtures(seed):
    rng = Random(seed)
    a, b, c = rng.randint(37, 59), rng.randint(9, 17), rng.randint(18, 29)
    return [
        ("Rounded bands", f"""
        int s = (int)(x % 97) - {a};
        int d = (s * 13 + (int)(x / 97) - 11) / 7;
        int z = d < -25 ? -25 : (d > 51 ? 51 : d);
        return (z + 25) * 11 + (s < 0 ? x % 11 : x % 7);
        """, f"""s = x % 97 - {a}
t = s*13 + x//97 - 11
q = abs(t)//7
d = 0-q if t < 0 else q
return (25+min(51,max(-25,d)))*11 + x%(11 if s < 0 else 7)"""),
        ("Circular distance", f"""
        int a = (x & 63), b = x >> 6;
        int d = a-b;
        if (d < 0) d = -d;
        if (d > 32) d = 64-d;
        int p = (a*{b}+b*5+3) % 37;
        return d*d + (d < p ? 3*p - d : p + 2*d) + (a==b ? 91 : 0);
        """, f"""u = x%64
v = x//64
d = min(abs(u-v),64-abs(u-v))
p = (u*{b}+5*v+3)%37
return d*d + (3*p-d if d<p else p+2*d) + (91 if u==v else 0)"""),
        ("Ordered samples", f"""
        int a=x&15,b=(x>>4)&15,c=x>>8;
        int lo = a<b?a:b, hi = a>b?a:b;
        if(c<lo) lo=c;
        if(c>hi) hi=c;
        int mid = a+b+c-lo-hi;
        return (hi-lo)*{c} + mid*mid + (mid==hi ? 7 : mid==lo ? 13 : 1)
               + (a>c ? b*3 : b/2);
        """, f"""a = x%16
b = (x//16)%16
c = x//256
m = a+b+c-max(a,b,c)-min(a,b,c)
return (max(a,b,c)-min(a,b,c))*{c}+m*m+(7 if m==max(a,b,c) else 13 if m==min(a,b,c) else 1)+(3*b if a>c else b//2)"""),
        ("Segmented tariff", f"""
        int n = x / 23, r = x % 23;
        int cost = n <= {a} ? n*5 : {a}*5+(n-{a})*3;
        if (n % 6 == 2 || r == 17) cost -= (cost + 4)/9;
        if (n > 112 && r < 5) cost += 21;
        return cost + ((r*r+5*n)%31);
        """, f"""n = x//23
r = x%23
v = 5*min(n,{a})+3*max(n-{a},0)
if n%6==2 or r==17:
    v = v-(v+4)//9
return v+(21 if n>112 and r<5 else 0)+(r*r+5*n)%31"""),
        ("Digit runs", f"""
        unsigned last = 7, score = {b}, streak = 0;
        for(int i=0;i<6;i++) {{
            unsigned v=x&3;
            x >>= 2;
            streak = v==last ? streak+1 : 1;
            score += (i+1)*(v+1)*streak;
            if (v < last) score += 3;
            last=v;
        }}
        return score;
        """, f"""total = {b}
prev = 7
count = 0
for i in range(6):
    d = (x>>(2*i))%4
    count = count+1 if prev==d else 1
    total = total + (i+1)*(d+1)*count + (3 if d<prev else 0)
    prev = d
return total"""),
        ("Quota allocation", f"""
        unsigned left = x%113+{a}, rate = x/113+2, sum=0;
        for(unsigned i=1;i<=9 && left;i++) {{
            unsigned take = (rate*i+left%7)%29+1;
            if (take>left) take=left;
            left-=take;
            sum+=take*(i+2);
            if(left%5==1) rate+=3;
        }}
        return sum+left*17;
        """, f"""n = x%113+{a}
r = x//113+2
s = 0
for i in range(1,10):
    k = min(n,(r*i+n%7)%29+1)
    n = n-k
    s = s+k*(i+2)
    if n%5==1:
        r = r+3
return s+17*n"""),
        ("Balanced steps", f"""
        int y = (x & 127)-63, target = (int)(x >> 7)*4-51, score=0;
        for(int i=1;i<=7;i++) {{
            int t = (target-y)*3;
            y += t / (i+2);
            int d = y > {b} ? y-{b} : {b}-y;
            score += (d+i)%19;
            target += (i&1) ? 5 : -8;
        }}
        return score*256+y+128;
        """, f"""y = x%128-63
target = (x//128)*4-51
s = 0
for i in range(1,8):
    t = 3*(target-y)
    k = abs(t)//(i+2)
    y = y + (k if t>=0 else -k)
    s = s + (abs(y-{b})+i)%19
    target = target + (5 if i%2 else -8)
return s*256+y+128"""),
        ("Base-seven carry", f"""
        unsigned s=0, carry=x%3;
        for(unsigned i=0;i<5;i++) {{
            unsigned d=x%7;
            x/=7;
            unsigned t=d*(i+3)+carry;
            carry=t/7;
            s=s*{b}+(t%7)+(d==carry?9:0);
        }}
        return s*8+carry;
        """, f"""k = x%3
s = 0
for i in range(5):
    d = x%7
    x = x//7
    t = d*(i+3)+k
    k = t//7
    s = s*{b}+t%7+9*(d==k)
return s*8+k"""),
        ("Reflected walk", f"""
        int p=x%{c}, v=1+(x>>8), total=0;
        for(int i=0;i<10;i++) {{
            p+=v;
            if(p>{c}) {{ p=2*{c}-p; v=-v; }}
            else if(p<0) {{ p=-p; v=-v; }}
            if ((x>>i)&1) v = v>0 ? v-2 : v+2;
            total += (i+1)*p + (v<0?1:0);
        }}
        return total*64+v+25;
        """, f"""p = x%{c}
v = x//256+1
s = 0
for i in range(10):
    p = p+v
    if p<0 or p>{c}:
        p = abs(p) if p<0 else 2*{c}-p
        v = -v
    if (x>>i)&1:
        v = v-2 if v>0 else v+2
    s = s+(i+1)*p+(v<0)
return 64*s+v+25"""),
        ("Two queues", f"""
        unsigned a=x&63, b=x>>6, s={b};
        for(unsigned i=0;i<12;i++) {{
            if(!a && !b) break;
            unsigned m=(s+i)%7+1;
            if(a>=b) {{
                unsigned k=a<m?a:m;
                a-=k;
                b+=k/3;
                s+=k*(i+1);
            }} else {{
                unsigned k=b<m?b:m;
                b-=k;
                a+=k/2;
                s+=k*(i+3);
            }}
            if(a==b) s+=11;
        }}
        return s*128+a+2*b;
        """, f"""a = x%64
b = x//64
s = {b}
for i in range(12):
    if a+b==0:
        break
    n = (s+i)%7+1
    k = min(n,max(a,b))
    if a>=b:
        a = a-k
        b = b+k//3
        s = s+k*(i+1)
    else:
        a = a+k//2
        b = b-k
        s = s+k*(i+3)
    s = s+11*(a==b)
return 128*s+a+2*b"""),
        ("Hysteresis", f"""
        int level=(int)(x%31)-15, mode=0, total=0;
        for(int i=0;i<12;i++) {{
            level += ((x>>i)&1) ? 6 : -4;
            if (mode==0 && level>=9) mode=1;
            else if(mode==1 && level<=-3) mode=0;
            if(mode) level-=3;
            level=level<-{c}? -{c}:level>{c}?{c}:level;
            total += (mode?i+1:0) + (level<0?-level:level);
        }}
        return total*128+(mode?64:0)+level+32;
        """, f"""v = x%31-15
m = 0
s = 0
for i in range(12):
    v = v+(6 if (x>>i)&1 else -4)
    m = (v>-3) if m else (v>=9)
    v = max(-{c},min({c},v-3*m))
    s = s+m*(i+1)+abs(v)
return 128*s+64*m+v+32"""),
        ("Rolling trend", f"""
        int a=x%17, b=(x/17)%17, c=x/289, sum=0;
        for(int i=1;i<=8;i++) {{
            int mean=(a+2*b+c+2)/4;
            int e=2*b-a-c;
            int n=mean + (e/3) + (int)((x>>i)&3)-1;
            if (n<0) n=0;
            if (n>{c}) n={c};
            sum += (n>b ? n-b : b-n)*(i+1);
            if ((a<=b && b<=c)||(a>=b && b>=c)) sum+=5;
            a=b; b=c; c=n;
        }}
        return sum*1024+b*32+c;
        """, f"""p = x%17
q = x//17%17
r = x//289
s = 0
for i in range(1,9):
    e = 2*q-p-r
    k = abs(e)//3
    v = (p+2*q+r+2)//4+(k if e>=0 else -k)+(x>>i)%4-1
    v = min({c},max(v,0))
    s = s+abs(v-q)*(i+1)+5*(min(p,r)<=q and q<=max(p,r))
    p = q
    q = r
    r = v
return s*1024+q*32+r"""),
    ]


def challenge(seed):
    """Three stages. Each stage takes a fresh 12-bit measurement."""
    parts = fixtures(seed)
    plans = [
        ("Coupled queues", (9, 5, 7)),
        ("Motion filter", (8, 11, 6)),
        ("Signal trend", (10, 6, 11)),
        ("Load balancer", (5, 9, 8)),
    ]
    result = []
    for name, indices in plans:
        c = ["unsigned input=x, out0, out1, out2;"]
        py = ["original = x"]
        for j, idx in enumerate(indices):
            _, body, rule = parts[idx]
            c.append("{" + body.replace("return ", f"out{j} = ") + "}")
            py.append(rule.replace("return ", f"out{j} = "))
            if j == 0:
                c.append("x=(out0*5 + input/3 + (out0%17==4 ? 11:0))%4096;")
                py.append("x = (out0*5 + original//3 + 11*(out0%17==4))%4096")
            if j == 1:
                c.append("""int diff=(int)(out1%509)-(int)(out0%503);
                int adjust=diff/13;
                if(diff< -75 || (diff==0 && input%5==2)) adjust+=23;
                x=(input+out1/11+out0%97+100+adjust)%4096;""")
                py.append("""diff = out1%509-out0%503
adj = diff//13 if diff>=0 else -((-diff)//13)
if diff< -75 or (diff==0 and original%5==2):
    adj = adj+23
x = (original+out1//11+out0%97+100+adj)%4096""")
        c.append("""unsigned lo=out0<out2?out0:out2, hi=out0>out2?out0:out2;
        unsigned med=out1<lo?lo:out1>hi?hi:out1;
        return med*7+out0%113+out1%229+out2%73;""")
        py.append("return 7*min(max(out0,out2),max(out1,min(out0,out2)))+out0%113+out1%229+out2%73")
        result.append((name, "\n".join(c), "\n".join(py)))
    return result
