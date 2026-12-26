import sqlite3,random,os,datetime as dt
random.seed(7)
import sys; p=sys.argv[1]
if os.path.exists(p): os.remove(p)
c=sqlite3.connect(p)
c.executescript('''
create table categories(id integer primary key, name text not null);
create table customers(id integer primary key, name text not null, email text not null unique, city text, tier text not null default 'standard', created_at datetime not null);
create table products(id integer primary key, category_id integer references categories(id), name text not null, price numeric(10,2) not null, stock integer not null);
create table orders(id integer primary key, customer_id integer not null references customers(id), status text not null, total numeric(10,2) not null, ordered_at datetime not null, shipped_at datetime);
create table order_items(id integer primary key, order_id integer not null references orders(id), product_id integer not null references products(id), quantity integer not null, price numeric(10,2) not null);
create view monthly_revenue as select strftime('%Y-%m',ordered_at) as month, sum(total) as revenue from orders where status<>'cancelled' group by 1;
create index orders_customer_id_idx on orders(customer_id);
''')
cats=['Kitchen','Garden','Books','Toys','Sports']
c.executemany('insert into categories values(?,?)',list(enumerate(cats,1)))
first='Asha Liam Noor Mateo Yuki Chloe Tomas Priya Elif Omar Ingrid Kofi Mei Diego Zara Nils Ama Ravi Lucia Sven'.split(); last='Garcia Kim Nguyen Smith Okafor Rao Berg Costa Silva Tanaka Haddad Meyer Lopez Novak Diaz'.split()
cities=['Pune','Lisbon','Oslo','Lagos','Osaka','Toronto','Lima']
base=dt.datetime(2025,1,3,9)
for i in range(1,601):
    n=f'{random.choice(first)} {random.choice(last)}'
    c.execute('insert into customers values(?,?,?,?,?,?)',(i,n,n.lower().replace(' ','.')+f'{i}@example.com',random.choice(cities),random.choice(['standard']*4+['gold']),str(base+dt.timedelta(hours=i*9))))
names='Kettle Lamp Trowel Atlas Puzzle Racket Bowl Planter Novel Kite Bottle Apron Rake Diary Robot Mat'.split()
for i in range(1,81): c.execute('insert into products values(?,?,?,?,?)',(i,random.randint(1,5),f'{random.choice(["Blue","Oak","Steel","Mini","Classic"])} {random.choice(names)}',round(random.uniform(5,140),2),random.randint(0,300)))
k=0
for i in range(1,4001):
    t=base+dt.timedelta(minutes=i*180+random.randint(0,900)); m=t.month+12*(t.year-2025)
    st=random.choices(['delivered','shipped','pending','cancelled'],[60,20,12,8])[0]
    tot=round(random.uniform(20,220)*(1+m*0.045),2)
    c.execute('insert into orders values(?,?,?,?,?,?)',(i,random.randint(1,600),st,tot,str(t),str(t+dt.timedelta(days=random.randint(1,5))) if st in('delivered','shipped') else None))
    for _ in range(random.randint(1,3)):
        k+=1; c.execute('insert into order_items values(?,?,?,?,?)',(k,i,random.randint(1,80),random.randint(1,4),round(random.uniform(5,140),2)))
c.commit()
