-- Northbeam Coffee: a small synthetic shop whose writes reach further than they look.
CREATE TABLE customers(
  id INTEGER PRIMARY KEY,
  name TEXT NOT NULL,
  email TEXT NOT NULL UNIQUE,
  city TEXT NOT NULL,
  loyalty_points INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE products(
  id INTEGER PRIMARY KEY,
  name TEXT NOT NULL,
  price REAL NOT NULL CHECK(price >= 0),
  stock INTEGER NOT NULL CHECK(stock >= 0)
);
CREATE TABLE orders(
  id INTEGER PRIMARY KEY,
  customer_id INTEGER NOT NULL REFERENCES customers(id) ON DELETE CASCADE,
  status TEXT NOT NULL,
  placed_on TEXT NOT NULL
);
CREATE INDEX orders_customer ON orders(customer_id);
CREATE TABLE order_items(
  id INTEGER PRIMARY KEY,
  order_id INTEGER NOT NULL REFERENCES orders(id) ON DELETE CASCADE,
  product_id INTEGER NOT NULL REFERENCES products(id),
  quantity INTEGER NOT NULL CHECK(quantity > 0)
);
CREATE INDEX items_order ON order_items(order_id);
CREATE TABLE audit_log(
  id INTEGER PRIMARY KEY,
  event TEXT NOT NULL,
  at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
);
INSERT INTO customers VALUES
  (1,'Ada Moreau','ada@example.com','Lyon',120),
  (2,'Bilal Haddad','bilal@example.com','Rabat',45),
  (3,'Chloe Laurent','chloe@example.com','Paris',310),
  (4,'Dmitri Volkov','dmitri@example.com','Riga',0),
  (5,'Emi Tanaka','emi@example.com','Osaka',85),
  (6,'Farah Aziz','farah@example.com','Tunis',210),
  (7,'Goran Ilic','goran@example.com','Split',15),
  (8,'Hana Novak','hana@example.com','Brno',60);
INSERT INTO products VALUES
  (1,'House espresso, 1 kg',24.5,38),
  (2,'Pour-over kettle',59.0,12),
  (3,'Ceramic mug',14.0,75),
  (4,'Paper filters, 100',6.5,140),
  (5,'Hand grinder',89.0,7);
INSERT INTO orders VALUES
  (101,1,'delivered','2026-03-02'),
  (102,3,'delivered','2026-03-05'),
  (103,3,'paid','2026-04-11'),
  (104,2,'cancelled','2026-04-12'),
  (105,5,'paid','2026-04-19'),
  (106,6,'delivered','2026-04-21'),
  (107,8,'paid','2026-05-02');
INSERT INTO order_items VALUES
  (1,101,1,2),(2,101,3,1),
  (3,102,2,1),(4,102,4,3),
  (5,103,5,1),
  (6,104,3,4),
  (7,105,1,1),(8,105,4,2),
  (9,106,5,1),(10,106,3,2),
  (11,107,1,3);
CREATE TRIGGER items_restock AFTER DELETE ON order_items BEGIN
  UPDATE products SET stock = stock + old.quantity WHERE id = old.product_id;
END;
CREATE TRIGGER customers_audit AFTER DELETE ON customers BEGIN
  INSERT INTO audit_log(event) VALUES('customer ' || old.id || ' deleted');
END;
CREATE TRIGGER prices_audit AFTER UPDATE OF price ON products WHEN old.price <> new.price BEGIN
  INSERT INTO audit_log(event) VALUES(old.name || ': ' || old.price || ' to ' || new.price);
END;
