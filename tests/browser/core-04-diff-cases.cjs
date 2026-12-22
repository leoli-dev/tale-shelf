// Independently specified examples, never derived from application diff output.
const r=(kind,number,text)=>({kind,number,text}),f=count=>({fold:count});
module.exports=[
 {name:'replacement',before:'甲\n乙\n丙',after:'甲\n乙改\n丙',changed:1,rows:[f(1),r('removed',2,'乙'),r('added',2,'乙改'),f(1)],full:[r('unchanged',1,'甲'),r('removed',2,'乙'),r('added',2,'乙改'),r('unchanged',3,'丙')]},
 {name:'append',before:'甲\n乙',after:'甲\n乙\n丙',changed:1,rows:[f(2),r('added',3,'丙')],full:[r('unchanged',1,'甲'),r('unchanged',2,'乙'),r('added',3,'丙')]},
 {name:'insertion',before:'甲\n丙',after:'甲\n乙\n丙',changed:1,rows:[f(1),r('added',2,'乙'),f(1)],full:[r('unchanged',1,'甲'),r('added',2,'乙'),r('unchanged',3,'丙')]},
 {name:'deletion',before:'甲\n乙\n丙',after:'甲\n丙',changed:1,rows:[f(1),r('removed',2,'乙'),f(1)],full:[r('unchanged',1,'甲'),r('removed',2,'乙'),r('unchanged',2,'丙')]},
 {name:'blank-trailing',before:'甲\n\n乙\n',after:'甲\n\n乙\n\n',changed:1,rows:[f(4),r('added',5,'')],full:[r('unchanged',1,'甲'),r('unchanged',2,''),r('unchanged',3,'乙'),r('unchanged',4,''),r('added',5,'')]},
 {name:'empty',before:'甲',after:'',changed:1,rows:[r('removed',1,'甲'),r('added',1,'')],full:[r('removed',1,'甲'),r('added',1,'')]},
];
