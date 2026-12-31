import re,random
from pathlib import Path
rng=random.Random(42)
pool=['黄昏时分，窗外的光落在纸页上，阅读器沿着段落的基线排列每一个汉字。','观察曲线的峰值和斜率，逐步增加采样密度，就能辨认细微的相位偏移。','在离散时间轴上，相邻两帧之间的差异可以描述信号局部的变化速度。','如果行尾恰好出现左括号，排版时应当把它和后面的文字放在同一行。','当页面宽度变化时，分式的高度和深度会影响相邻文字之间的距离。','沿着山脊延伸的雾层渐渐变薄，远处的树林从灰色过渡到明亮的青绿色。','镜面反射与漫反射的比例随视角改变。为了保留暗部的层次，需要同时考虑曝光和映射函数。','设想读者突然跳到最后一节，再返回开头，正文的位置是否仍然稳定？']
han=lambda s:len(re.findall('[一-鿿]',s))
def generate(n):
 end='## 全文终点 '+str(n)+'\n\n墨衡压力测试结束。\n'
 left=n-han(end);out=[];i=0
 while left>270:
  i+=1
  t=(f'## 第 {i} 节 · 采样与排版\n\n' if i%5==1 else '')+''.join(rng.sample(pool,5))+rf'取 $x_{{{i}}}=\sqrt{{1+t^2}}$，进一步考察积分与误差。'+'\n\n'
  if i%3==1:t+='$$\n'+rf'F_{{{i}}}(t)=\int_0^t \frac{{x^2}}{{1+x^2}}\,dx+\sum_{{k=1}}^{{{i}}}\frac{{1}}{{k^2}}'+'\n$$\n\n'
  left-=han(t);out.append(t)
 s=''.join(out)+''.join(re.findall('[一-鿿]',''.join(pool)*3)[:left])+'。\n\n'+end
 assert han(s)==n
 Path(f'{n}.md').write_text(s);print(n,i,s.count('$$')//2,len(s.encode()))
 return s
for n in [100000,1000000]:
 s=generate(n)
 if n==1000000:
  single=re.sub(r'\$\$\n([^\n]+)\n\$\$',r'$\1$',s)
  single=re.sub(r'^## ','',single,flags=re.M).replace('\n','')
  assert han(single)==n
  Path('single.md').write_text(single);print('single',len(single.encode()))
